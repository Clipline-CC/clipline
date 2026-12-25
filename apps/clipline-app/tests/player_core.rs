//! Behavioral tests for the pure review-player logic in `ui/player-core.js`.
//!
//! The file is evaluated in Boa (pure-Rust JS interpreter), so these run on both
//! CI OSes with no Node/npm toolchain. `player-core.js` must stay DOM-free and
//! Tauri-free for this to work — that constraint is the point.

use boa_engine::{Context, Source};
use std::fs;
use std::path::Path;

fn player_core_context() -> Context {
    let mut context = Context::default();
    for name in ["presentation-core.js", "player-core.js"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui").join(name);
        let source =
            fs::read_to_string(path).unwrap_or_else(|error| panic!("read {name}: {error}"));
        context
            .eval(Source::from_bytes(&source))
            .unwrap_or_else(|error| {
                panic!("{name} evaluates without DOM or Tauri globals: {error}")
            });
    }
    context
}

#[test]
fn league_combo_window_history_and_tiles() {
    let mut ctx = player_core_context();
    eval(&mut ctx, include_str!("../ui/league-spells.js"));
    assert_eq!(eval(&mut ctx, r#"
        const inputs = [1, 13, 25].map(t_s => ({t_s}));
        const win = PlayerCore.comboCastWindow(inputs, PlayerCore.comboCastBlock(12), 36).join();
        const pad = [11.399, 11.4, 24.049, 24.05].map(t_s => PlayerCore.comboCastWindow([{t_s}], 1, 36).includes(1)).join();
        const keys = [..."qqfrweq"].map((action, i) => ({action, t_s: i / 10}));
        const at = t => PlayerCore.comboAt(keys, t).map(x => x.action).join("");
        const carry = [0, .49, .5].map(t => PlayerCore.comboAt([{t_s:-2.5}, {t_s:-1.5}], t).length).join();
        const summary = {champion_name:"Riven", summoner_spells:[{name:"Flash"}, {name:"Ignite", asset_key:"SummonerDot"}]};
        const tile = i => { const t = PlayerCore.comboTile(i, summary, LeagueSpells, {}); return t.key + "/" + t.label; };
        [win, pad, at(0.6), at(0.1), at(2.6), carry,
         tile({action:"q", binding:"M4"}), tile({action:"d"}), tile({action:"f"}), tile({action:"item", slot:3, id:3157, binding:"T"})].join("|")
    "#), "1,0,2|false,true,true,false|qfrweq|qq||2,2,0|RivenTriCleave/M4|SummonerFlash/D|SummonerDot/F|3157/T");
}

#[test]
fn aatrox_q_stages_use_their_own_art_and_no_other_champion_does() {
    let mut ctx = player_core_context();
    eval(&mut ctx, include_str!("../ui/league-spells.js"));
    assert_eq!(eval(&mut ctx, r#"
        const requested = [], options = {proxyUrl: url => { requested.push(url.split("/").slice(-4).join("/")); return ""; }};
        const tile = (champion_name, action, stage) => PlayerCore.comboTile({action, stage}, {champion_name}, LeagueSpells, options);
        tile("Aatrox", "q", 2); tile("Aatrox", "q", 3);
        [...requested.slice(0, 2), tile("Aatrox", "q").key, tile("Aatrox", "w", 2).key, tile("Riven", "q", 3).key].join("|")
    "#), "aatrox/hud/icons2d/aatrox_q2.png|aatrox/hud/icons2d/aatrox_q3.png|AatroxQ|AatroxW|RivenTriCleave");
}

#[test]
fn backgrounded_audio_save_failure_blocks_export_until_a_successful_retry() {
    let mut ctx = Context::default();
    let app = include_str!("../ui/app-core.js");
    let saves = &app[app.find("function queueAudioSelectionSave(").unwrap()
        ..app.find("function resetSelectedAudioTracks(").unwrap()];
    ctx.eval(Source::from_bytes(saves)).unwrap();
    eval(&mut ctx, r#"
        var pendingAudioSelectionSave = Promise.resolve(), audioSelectionSaveErrors = new Map();
        var clip = {path:"a.mp4"}, currentClip = clip, clipsCache = [clip];
        var GalleryWindowCore = {clipPathKey: path => path};
        var isCloudOnlyReviewClip = () => false, setSavedAudioTrackIds = () => {};
        var captureForegroundWork = () => 1, isForegroundWorkCurrent = () => false;
        var localClipPaths = () => new Set(["a.mp4"]);
        var errors = [], setError = message => errors.push(message);
        var invoke = () => Promise.reject("disk full"), results = [];
        function tryExport() {
            queueAudioSelectionSave(clip, ["output"]);
            flushAudioSelectionSave(clip.path).then(
                () => results.push("export"), error => results.push(error.message));
        }
        tryExport();
    "#);
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "results.join(',')"), "disk full");
    assert_eq!(eval(&mut ctx, "errors.length"), "0");
    eval(&mut ctx, "invoke = () => Promise.resolve(); tryExport();");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "results.join(',')"), "disk full,export");
}

#[test]
fn group_preload_arms_by_playback_time_and_only_disarms_on_a_backward_seek() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            r#"
            const shouldPreload = (currentTime, playbackRate, playing, armed, seeked) =>
                PlayerCore.shouldPreloadGroupMember({
                    duration: 60, currentTime, playbackRate, playing, armed, seeked
                });
            [
                shouldPreload(49.9, 2, true, false, false),
                shouldPreload(50, 2, true, false, false),
                shouldPreload(55, 0.5, true, false, false),
                shouldPreload(59, 1, false, false, false),
                shouldPreload(10, 1, false, true, false),
                shouldPreload(44, 2, false, true, true),
                shouldPreload(43.9, 2, false, true, true),
                shouldPreload(43.9, 2, true, true, false),
                shouldPreload(59, 0, true, false, false),
                shouldPreload(NaN, 1, true, false, false),
            ].join(',')
            "#,
        ),
        "false,true,false,false,true,true,false,true,false,false"
    );
}

#[test]
fn full_display_selection_preserves_intent_across_mode_changes_and_disconnects() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, "PlayerCore.captureSelectionValue({capture_mode:'display_monitor',capture_display_id:'screen2'})"), "display:screen2");
    assert_eq!(eval(&mut ctx, "PlayerCore.captureSelectionValue({capture_mode:'primary_monitor'})"), "primary_monitor");
    // A legacy region stays fixed, even if its saved bounds covered the monitor.
    assert_eq!(eval(&mut ctx, "PlayerCore.captureSelectionValue({capture_mode:'display_region',capture_region:{display_id:'screen2',x:0,y:0,width:1280,height:720}})"), "display_region");
    assert_eq!(eval(&mut ctx, "JSON.stringify(PlayerCore.captureSettingsForSelection('display:disconnected', {x:10,y:20,width:300,height:200}))"),
        r#"{"capture_mode":"display_monitor","capture_display_id":"disconnected","capture_region":{"x":10,"y":20,"width":300,"height":200}}"#);
    assert_eq!(eval(&mut ctx, "JSON.stringify(PlayerCore.captureSettingsForSelection('display_region', {width:640,height:360}))"),
        r#"{"capture_mode":"display_region","capture_display_id":null,"capture_region":{"width":640,"height":360}}"#);
}

#[test]
fn capture_dropdown_preserves_unavailable_display_and_fixed_region() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      const { captureSelectionValue, captureSettingsForSelection, captureSourceLabel } = PlayerCore;
      const select = { options: [], value: '', replaceChildren() { this.options = []; }, appendChild(option) { this.options.push(option); } };
      const fields = { 'set-capture': select, 'capture-region-editor': {} };
      const $ = (id) => fields[id];
      const document = { createElement: () => ({ value: '', textContent: '' }) };
      const displays = [{id:'screen2',name:'Display 2',x:0,y:0,width:1280,height:720}];
      let source = {capture_mode:'display_monitor',capture_display_id:'missing'};
      const settingsFormSource = () => source;
      let regionState = {display_id:'screen2',x:0,y:0,width:1280,height:720};
      const settingsIndicatorBaseline = false;
    "#)).unwrap();
    let source = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/settings-capture.js")).unwrap();
    ctx.eval(Source::from_bytes(&source)).unwrap();
    ctx.eval(Source::from_bytes("syncCaptureBackendSummary = () => {}; updateCaptureStatus = () => {}; renderRegionEditor = () => {}; renderCaptureTargetSelect();")).unwrap();
    assert_eq!(eval(&mut ctx, "select.value"), "display:missing");
    assert_eq!(eval(&mut ctx, "selectedCaptureSettings().capture_display_id"), "missing");
    assert_eq!(eval(&mut ctx, "select.options.find(o => o.value === select.value).textContent"), "Selected full display (unavailable)");
    ctx.eval(Source::from_bytes("source = {capture_mode:'display_region',capture_region:regionState}; renderCaptureTargetSelect();")).unwrap();
    assert_eq!(eval(&mut ctx, "select.value"), "display_region");
    ctx.eval(Source::from_bytes("select.value = 'display:screen2'; syncCaptureFields();")).unwrap();
    assert_eq!(eval(&mut ctx, "selectedCaptureSettings().capture_mode"), "display_monitor");
    assert_eq!(eval(&mut ctx, "selectedCaptureSettings().capture_region === regionState"), "true");
    assert_eq!(eval(&mut ctx, "fields['capture-region-editor'].hidden"), "true");
}

#[test]
fn shared_presentation_normalizes_names_labels_and_dates() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "['clip.MP4','clip.mov','clip.MKV','clip.webm','clip.avi'].map(PresentationCore.clipNameStem)"
        ),
        "[\"clip\",\"clip\",\"clip\",\"clip\",\"clip.avi\"]"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PresentationCore.markerKindLabel('multiKill', '')"
        ),
        "multi Kill"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PresentationCore.markerKindLabel('multiKill', 'Spree')"
        ),
        "Spree"
    );
    assert_eq!(
        eval(&mut ctx, "PresentationCore.formatClipTitle(6, 18, 0, 5)"),
        "Jul 18 · 12:05 AM"
    );
}

/// Evaluate an expression and return its string conversion ("null" for null).
fn eval(context: &mut Context, expr: &str) -> String {
    let value = context
        .eval(Source::from_bytes(expr))
        .unwrap_or_else(|err| panic!("eval `{expr}`: {err}"));
    value
        .to_string(context)
        .unwrap_or_else(|err| panic!("stringify `{expr}`: {err}"))
        .to_std_string_escaped()
}

/// Evaluate an expression through JSON.stringify for structural comparison.
fn eval_json(context: &mut Context, expr: &str) -> String {
    eval(context, &format!("JSON.stringify({expr})"))
}

#[test]
fn fmt_dur_carries_seconds_into_minutes() {
    let mut ctx = player_core_context();
    // Splitting minutes before rounding renders 59.6 as "0:60".
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtDur(59.6)"), "1:00");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtDur(0)"), "0:00");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtDur(90)"), "1:30");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtDur(605.4)"), "10:05");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtDur(NaN)"), "?");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtDur(null)"), "?");
}

#[test]
fn encoder_caveat_only_warns_for_undecodable_non_h264_codecs() {
    let mut ctx = player_core_context();
    // H.264 always plays — never a caveat, regardless of the decodable set.
    assert_eq!(
        eval(&mut ctx, "PlayerCore.encoderCodecCaveat('h264', [])"),
        "null"
    );
    // HEVC/AV1 warn when not in the decodable set...
    assert!(eval(&mut ctx, "PlayerCore.encoderCodecCaveat('hevc', ['h264'])").contains("HEVC"));
    assert!(eval(&mut ctx, "PlayerCore.encoderCodecCaveat('av1', ['h264'])").contains("AV1"));
    // ...and stay quiet once the player reports it can decode them.
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.encoderCodecCaveat('av1', ['h264','av1'])"
        ),
        "null"
    );
}

#[test]
fn video_decode_probes_cover_hevc_and_av1_mp4_profiles() {
    let mut ctx = player_core_context();
    let codecs = eval_json(&mut ctx, "PlayerCore.videoDecodeProbes().map(p => p.codec)");
    assert_eq!(codecs, "[\"hevc\",\"av1\"]");
    // Each probe is a concrete mp4 codec query for canPlayType.
    assert!(eval(&mut ctx, "PlayerCore.videoDecodeProbes()[0].mime").contains("hvc1"));
    assert!(eval(&mut ctx, "PlayerCore.videoDecodeProbes()[1].mime").contains("av01"));
}

#[test]
fn clip_paths_match_legacy_windows_canonical_forms() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            r#"PlayerCore.sameClipPath('D:\\Videos\\Clipline\\clip.mp4', '\\\\?\\D:\\Videos\\Clipline\\clip.mp4')"#,
        ),
        "true"
    );
    assert_eq!(
        eval(
            &mut ctx,
            r#"PlayerCore.sameClipPath('d:/videos/clipline/CLIP.mp4', 'D:\\Videos\\Clipline\\clip.mp4')"#,
        ),
        "true"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.sameClipPath('/Clips/clip.mp4', '/clips/clip.mp4')",
        ),
        "false"
    );
}

#[test]
fn clip_file_label_prefers_name_and_never_leaks_folders() {
    let mut ctx = player_core_context();
    // The recorded file name wins when present.
    assert_eq!(
        eval(
            &mut ctx,
            r#"PlayerCore.clipFileLabel({ name: 'Ranked win.mp4', path: 'C:\\Users\\me\\Videos\\Clipline\\Ranked win.mp4' })"#,
        ),
        "Ranked win.mp4"
    );
    // Without a name, only the final path segment is shown — never the folders.
    assert_eq!(
        eval(
            &mut ctx,
            r#"PlayerCore.clipFileLabel({ path: 'C:\\Users\\me\\Videos\\Clipline\\clip.mp4' })"#,
        ),
        "clip.mp4"
    );
    // Long (\\?\) device paths and forward slashes degrade to the file name too.
    assert_eq!(
        eval(
            &mut ctx,
            r#"PlayerCore.clipFileLabel({ path: '\\\\?\\C:\\secret\\folders\\clip.mp4' })"#,
        ),
        "clip.mp4"
    );
    assert_eq!(
        eval(&mut ctx, r#"PlayerCore.clipFileLabel({ path: 'C:/Clips/clip.mp4' })"#),
        "clip.mp4"
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.clipFileLabel(null)"), "");
}

#[test]
fn cloud_library_entries_filter_sort_and_mark_local_availability() {
    let mut ctx = player_core_context();
    let entries = eval_json(
        &mut ctx,
        r#"PlayerCore.cloudLibraryEntries({
          old: {
            local_clip_id: 'old',
            path: 'C:/Clips/old clip.mp4',
            remote_url: 'https://clips.example.com/old',
            visibility: 'public',
            upload_status: 'uploaded_public',
            updated_at_unix: 10
          },
          pending: {
            local_clip_id: 'pending',
            path: 'C:/Clips/pending clip.mp4',
            remote_url: 'https://clips.example.com/pending',
            visibility: 'private',
            upload_status: 'processing',
            updated_at_unix: 30
          },
          localGone: {
            local_clip_id: 'gone',
            path: 'C:/Clips/gone clip.mp4',
            remote_url: 'https://clips.example.com/gone',
            visibility: 'unlisted',
            upload_status: 'uploaded_processing',
            updated_at_unix: 20
          },
          failed: {
            local_clip_id: 'failed',
            path: 'C:/Clips/failed clip.mp4',
            remote_url: 'https://clips.example.com/failed',
            upload_status: 'failed',
            updated_at_unix: 40
          },
          localOnly: {
            local_clip_id: 'local',
            path: 'C:/Clips/local only.mp4',
            upload_status: 'not_uploaded',
            updated_at_unix: 50
          }
        }, [
          { path: 'C:/Clips/pending clip.mp4' },
          { path: 'C:/Clips/old clip.mp4' }
        ])"#,
    );

    assert_eq!(
        entries,
        r#"[{"local_clip_id":"pending","path":"C:/Clips/pending clip.mp4","title":"pending clip","remote_url":"https://clips.example.com/pending","visibility":"private","upload_status":"processing","updated_at_unix":30,"local_available":true},{"local_clip_id":"gone","path":"C:/Clips/gone clip.mp4","title":"gone clip","remote_url":"https://clips.example.com/gone","visibility":"unlisted","upload_status":"uploaded_processing","updated_at_unix":20,"local_available":false},{"local_clip_id":"old","path":"C:/Clips/old clip.mp4","title":"old clip","remote_url":"https://clips.example.com/old","visibility":"public","upload_status":"uploaded_public","updated_at_unix":10,"local_available":true}]"#
    );
}

#[test]
fn cloud_library_entries_match_legacy_windows_canonical_paths() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            r#"PlayerCore.cloudLibraryEntries({
              legacy: {
                local_clip_id: 'legacy',
                path: '\\\\?\\D:\\Videos\\Clipline\\clip.mp4',
                remote_url: 'https://clips.example.com/legacy',
                visibility: 'public',
                upload_status: 'uploaded_public',
                updated_at_unix: 10
              }
            }, [{ path: 'D:\\Videos\\Clipline\\clip.mp4' }])[0].local_available"#,
        ),
        "true"
    );
}

#[test]
fn authoritative_cloud_library_hides_deleted_upload_history_but_keeps_active_uploads() {
    let mut ctx = player_core_context();
    let entries = eval_json(
        &mut ctx,
        r#"PlayerCore.cloudLibraryEntries({
          deleted: {
            local_clip_id: 'deleted',
            path: 'C:/Clips/deleted.mp4',
            remote_clip_id: 'missing-remote',
            remote_url: 'https://clips.example.com/missing-remote',
            upload_status: 'uploaded_public',
            updated_at_unix: 10
          },
          active: {
            local_clip_id: 'active',
            path: 'C:/Clips/active.mp4',
            remote_clip_id: 'processing-remote',
            remote_url: 'https://clips.example.com/processing-remote',
            upload_status: 'uploaded_processing',
            updated_at_unix: 20
          }
        }, [], [], true)"#,
    );

    assert_eq!(
        entries,
        r#"[{"local_clip_id":"active","path":"C:/Clips/active.mp4","title":"active","remote_url":"https://clips.example.com/processing-remote","visibility":"public","upload_status":"uploaded_processing","updated_at_unix":20,"local_available":false,"remote_clip_id":"processing-remote"}]"#
    );
}

#[test]
fn cloud_library_entries_prefer_authoritative_cloud_list() {
    let mut ctx = player_core_context();
    let entries = eval_json(
        &mut ctx,
        r#"PlayerCore.cloudLibraryEntries({
          localKnown: {
            local_clip_id: 'localKnown',
            path: 'C:/Clips/local known.mp4',
            remote_clip_id: 'remote-known-old',
            remote_url: 'https://clips.example.com/old-known',
            visibility: 'private',
            upload_status: 'uploaded_private',
            updated_at_unix: 10
          },
          localOnlyHistory: {
            local_clip_id: 'localOnlyHistory',
            path: 'C:/Clips/local history.mp4',
            remote_clip_id: 'remote-history',
            remote_url: 'https://clips.example.com/history',
            visibility: 'public',
            upload_status: 'uploaded_public',
            updated_at_unix: 20
          }
        }, [
          { path: 'C:/Clips/local known.mp4' },
          { path: 'C:/Clips/local history.mp4' }
        ], [
          {
            remote_clip_id: 'remote-known',
            local_clip_id: 'localKnown',
            title: 'Server Known',
            remote_url: '',
            visibility: 'private',
            upload_status: 'uploaded_private',
            updated_at_unix: 40
          },
          {
            remote_clip_id: 'remote-cloud-only',
            local_clip_id: null,
            title: 'Other Device',
            remote_url: 'https://clips.example.com/clip/remote-cloud-only',
            visibility: 'unlisted',
            upload_status: 'uploaded_public',
            updated_at_unix: 30
          }
        ])"#,
    );

    assert_eq!(
        entries,
        r#"[{"local_clip_id":"localKnown","path":"C:/Clips/local known.mp4","title":"Server Known","remote_url":"","visibility":"private","upload_status":"uploaded_private","updated_at_unix":40,"local_available":true,"remote_clip_id":"remote-known"},{"local_clip_id":"","path":"","title":"Other Device","remote_url":"https://clips.example.com/clip/remote-cloud-only","visibility":"unlisted","upload_status":"uploaded_public","updated_at_unix":30,"local_available":false,"remote_clip_id":"remote-cloud-only"},{"local_clip_id":"localOnlyHistory","path":"C:/Clips/local history.mp4","title":"local history","remote_url":"https://clips.example.com/history","visibility":"public","upload_status":"uploaded_public","updated_at_unix":20,"local_available":true,"remote_clip_id":"remote-history"}]"#
    );
}

#[test]
fn cloud_library_entries_keep_private_uploads_without_share_urls() {
    let mut ctx = player_core_context();
    let entries = eval_json(
        &mut ctx,
        r#"PlayerCore.cloudLibraryEntries({
          privateClip: {
            local_clip_id: 'privateClip',
            path: 'C:/Clips/private.mp4',
            remote_clip_id: 'remote-private',
            remote_url: null,
            visibility: 'private',
            upload_status: 'uploaded_private',
            updated_at_unix: 50
          }
        }, [{ path: 'C:/Clips/private.mp4' }])"#,
    );

    assert_eq!(
        entries,
        r#"[{"local_clip_id":"privateClip","path":"C:/Clips/private.mp4","title":"private","remote_url":"","visibility":"private","upload_status":"uploaded_private","updated_at_unix":50,"local_available":true,"remote_clip_id":"remote-private"}]"#
    );
}

#[test]
fn fmt_tenths_keeps_a_tenth_and_carries() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtTenths(0)"), "0:00.0");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtTenths(7.34)"), "0:07.3");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtTenths(59.97)"), "1:00.0");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtTenths(75.25)"), "1:15.3");
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtTenths(NaN)"), "?");
}

#[test]
fn fmt_bytes_switches_units_at_a_gigabyte() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtBytes(5 * 1024 * 1024)"),
        "5.0 MB"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtBytes(1536 * 1024 * 1024)"),
        "1.5 GB"
    );
}

#[test]
fn clip_size_switches_from_megabytes_to_gigabytes() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtMegabytes(1559.7)"),
        "1.5 GB"
    );
}

#[test]
fn library_storage_usage_formats_used_bytes_and_quota() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.fmtLibraryStorageUsage(8.4 * 1024 * 1024 * 1024, 100)"
        ),
        "8.4 GB / 100 GB"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.fmtLibraryStorageUsage(512 * 1024 * 1024, 0)"
        ),
        "512.0 MB / no limit"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.fmtLibraryStorageUsage(10 * 1024 * 1024, 0.01)"
        ),
        "10.0 MB / 0.01 GB"
    );
}

#[test]
fn setting_duration_labels_are_human_readable() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.settingDurationLabel(45)"),
        "45 sec"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.settingDurationLabel(60)"),
        "1 min"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.settingDurationLabel(90)"),
        "1 min 30 sec"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.settingDurationLabel(120)"),
        "2 min"
    );
}

#[test]
fn basic_fps_scales_the_estimate_once() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, r#"[30, 60, 90, 120].map(fps => {
            const {bitrate} = PlayerCore.recordingQualityPreset(1, '1080p', fps);
            return PlayerCore.replaySizeSummary(30, bitrate, fps, 'constant').size;
        })"#),
        r#"["~14.3 MB","~28.6 MB","~42.9 MB","~57.2 MB"]"#,
    );
}

#[test]
fn basic_fps_respects_minimum_and_displays_quarter_mbps() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, "PlayerCore.recordingQualityPreset(0, '480p', 30).bitrate"), "1");
    let label = eval(&mut ctx, "PlayerCore.recordingQualitySummary(PlayerCore.recordingQualityPreset(0, '720p', 30))");
    assert!(label.contains("1.25 Mbps"), "{label}");
}

#[test]
fn replay_size_uses_the_video_rate_for_the_whole_window() {
    let mut ctx = player_core_context();
    let basic = eval_json(
        &mut ctx,
        "PlayerCore.replaySizeSummary(30, PlayerCore.recordingQualityPreset(1, '1080p').bitrate, 60, 'variable')",
    );
    assert_eq!(basic, r#"{"size":"~28.6 MB","detail":"30 sec at 60 FPS · Video only · Varies by scene","buffer":"Replay RAM ~28.6 MB · 64 MB budget"}"#);
    let faster = eval_json(
        &mut ctx,
        "PlayerCore.replaySizeSummary(30, 8, 120, 'constant')",
    );
    assert_eq!(faster, r#"{"size":"~28.6 MB","detail":"30 sec at 120 FPS · Video only","buffer":"Replay RAM ~28.6 MB · 64 MB budget"}"#);
    let advanced = eval_json(
        &mut ctx,
        "PlayerCore.replaySizeSummary(120, 99.75, 120, 'constant')",
    );
    assert!(advanced.contains("1.4 GB") && advanced.contains("2 min"));
    let editing = eval_json(
        &mut ctx,
        "PlayerCore.replaySizeSummary(30, NaN, 60, 'constant')",
    );
    assert_eq!(editing, r#"{"size":"","detail":"Enter a valid bitrate and FPS to see the estimate.","buffer":""}"#);
}

#[test]
fn replay_ram_distinguishes_expected_video_from_buffer_headroom() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.replaySizeSummary(60, 8, 60, 'variable').buffer"),
        "Replay RAM ~57.2 MB · 114.4 MB budget"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.replaySizeSummary(120, 80, 120, 'constant').buffer"),
        "Replay RAM ~1.1 GB · 2.2 GB budget"
    );
}

#[test]
fn disk_replay_does_not_claim_a_memory_buffer() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.replaySizeSummary(30, 8, 60, 'variable', true).buffer"),
        "Replay buffer on disk"
    );
}

#[test]
fn recording_quality_labels_include_bitrate_amounts() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.recordingQualityPreset(0)"),
        r#"{"id":"compact","label":"Compact","hint":"smaller files","bitrate":6}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.recordingQualityPreset(1)"),
        r#"{"id":"balanced","label":"Balanced","hint":"good default","bitrate":12}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.recordingQualityPreset(2)"),
        r#"{"id":"sharp","label":"Sharp","hint":"more detail","bitrate":24}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.recordingQualityPreset(3)"),
        r#"{"id":"maximum","label":"Maximum","hint":"largest files","bitrate":40}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.recordingQualityPreset(1, '720p')"),
        r#"{"id":"balanced","label":"Balanced","hint":"good default","bitrate":5}"#
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.qualityIndexForBitrate(13)"), "1");
    assert_eq!(eval(&mut ctx, "PlayerCore.qualityIndexForBitrate(35)"), "3");
    assert_eq!(eval(&mut ctx, "PlayerCore.qualityIndexForId('sharp')"), "2");
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.recordingQualitySummary(PlayerCore.recordingQualityPreset(2))"
        ),
        "Sharp quality - more detail. 24 Mbps."
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.recordingQualitySummary(PlayerCore.recordingQualityPreset(1, '1080p'), 'variable')"
        ),
        "Balanced quality - good default. Variable bitrate (8 Mbps reference)."
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.recordingQualitySummary(PlayerCore.recordingQualityPreset(1, '1080p'), 'constant')"
        ),
        "Balanced quality - good default. Target bitrate of 8 Mbps."
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.normalizeVideoRateControl()"), "variable");
    assert_eq!(eval(&mut ctx, "PlayerCore.normalizeVideoRateControl('variable')"), "variable");
    assert_eq!(eval(&mut ctx, "PlayerCore.normalizeVideoRateControl('constant')"), "constant");
    assert!(
        eval(&mut ctx, "PlayerCore.rateControlSummary('variable')")
            .contains("can exceed")
    );
    assert!(
        eval(&mut ctx, "PlayerCore.rateControlSummary('constant')")
            .contains("target bitrate")
    );
}

#[test]
fn smoothness_slider_maps_to_valid_fps_values() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.smoothnessPreset(0)"),
        r#"{"fps":30,"label":"30 FPS","hint":"lighter on the PC"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.smoothnessPreset(1)"),
        r#"{"fps":60,"label":"60 FPS","hint":"good default for most games"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.smoothnessPreset(2)"),
        r#"{"fps":90,"label":"90 FPS","hint":"smoother for high-refresh play"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.smoothnessPreset(3)"),
        r#"{"fps":120,"label":"120 FPS","hint":"best for high-refresh footage"}"#
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.smoothnessIndexForFps(60)"), "1");
    assert_eq!(eval(&mut ctx, "PlayerCore.smoothnessIndexForFps(90)"), "2");
    assert_eq!(eval(&mut ctx, "PlayerCore.smoothnessIndexForFps(120)"), "3");
}

#[test]
fn output_resolution_options_have_stable_ids_and_fallback() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.outputResolutionOption('1080p')"),
        r#"{"id":"1080p","label":"1080p","hint":"up to 1920 x 1080"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.outputResolutionOption('unknown')"),
        r#"{"id":"source","label":"Source","hint":"uses the captured size"}"#
    );
}

#[test]
fn capture_source_labels_are_sidebar_friendly() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.captureSourceLabel({ capture_mode: 'primary_monitor' })"
        ),
        "Desktop"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.captureSourceLabel({ capture_mode: 'window_title', window_title: 'League of Legends' })"
        ),
        "Window: League of Legends"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.captureSourceLabel({ capture_mode: 'display_region' })"
        ),
        "Display region"
    );
}

#[test]
fn fmt_ago_is_pure_in_now() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtAgo(1000, 958)"), "just now");
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtAgo(1000, 940)"),
        "1 minute ago"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtAgo(1000, 700)"),
        "5 minutes ago"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtAgo(11800, 1000)"),
        "3 hours ago"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtAgo(1000000, 827200)"),
        "2 days ago"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.fmtAgo(2000000, 185600)"),
        "3 weeks ago"
    );
    // Clock skew must not produce negative ages.
    assert_eq!(eval(&mut ctx, "PlayerCore.fmtAgo(1000, 1005)"), "just now");
}

#[test]
fn clamp_time_and_percent_respect_duration() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, "PlayerCore.clampTime(-3, 10)"), "0");
    assert_eq!(eval(&mut ctx, "PlayerCore.clampTime(12, 10)"), "10");
    // Unknown duration must not clamp the high side to zero.
    assert_eq!(eval(&mut ctx, "PlayerCore.clampTime(5, 0)"), "5");
    assert_eq!(eval(&mut ctx, "PlayerCore.percentFor(5, 10)"), "50");
    assert_eq!(eval(&mut ctx, "PlayerCore.percentFor(15, 10)"), "100");
    assert_eq!(eval(&mut ctx, "PlayerCore.percentFor(3, 0)"), "0");
}

#[test]
fn relative_seek_accumulates_from_logical_target() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.relativeSeekTarget(5, 10, 5, 60)"),
        "15"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.relativeSeekTarget(58, null, 5, 60)"),
        "60"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "[5, 5, 5, 5, 5].reduce((target, delta) => PlayerCore.relativeSeekTarget(0, target, delta, 60), null)"
        ),
        "25"
    );
}

#[test]
fn logical_seek_survives_early_seeked_and_source_swap() {
    let mut ctx = player_core_context();
    let result = eval_json(
        &mut ctx,
        r#"
        (() => {
          let state = PlayerCore.createLogicalSeekState();
          state = PlayerCore.beginSourceAssignment(state, 1, 10, 60);
          let decision = PlayerCore.metadataSeekDecision(state, 1, 60);
          state = decision.state;
          state = PlayerCore.seekedDecision(state, 1, 10, 60).state;
          for (const delta of [5, 5, 5, 5, 5]) {
            const target = PlayerCore.relativeSeekTarget(10, state.targetTime, delta, 60);
            state = PlayerCore.requestLogicalSeek(state, target, 60);
          }
          state = PlayerCore.beginSourceAssignment(state, 2, 0, 60);
          const early = PlayerCore.seekedDecision(state, 2, 0, 60);
          const metadata = PlayerCore.metadataSeekDecision(early.state, 2, 60);
          const prior = PlayerCore.seekedDecision(metadata.state, 2, 30, 60);
          const arrived = PlayerCore.seekedDecision(prior.state, 2, 35, 60);
          return {
            targetAfterEarlyEvent: early.state.targetTime,
            earlyApply: early.applyTime,
            metadataApply: metadata.applyTime,
            priorApply: prior.applyTime,
            confirmed: arrived.confirmed,
            finalTarget: arrived.state.targetTime,
          };
        })()
        "#,
    );

    assert_eq!(
        result,
        r#"{"targetAfterEarlyEvent":35,"earlyApply":null,"metadataApply":35,"priorApply":35,"confirmed":true,"finalTarget":null}"#
    );
}

#[test]
fn logical_seek_ignores_invalid_requests_and_clamps_when_metadata_arrives() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            r#"
            (() => {
              let state = PlayerCore.createLogicalSeekState();
              state = PlayerCore.requestLogicalSeek(state, 75, 0);
              state = PlayerCore.requestLogicalSeek(state, NaN, 0);
              const metadata = PlayerCore.metadataSeekDecision(
                PlayerCore.beginSourceAssignment(state, 7, 0, 60),
                7,
                60,
              );
              return {
                applyTime: metadata.applyTime,
                logical: PlayerCore.logicalPlaybackTime(metadata.state, 0, 60),
              };
            })()
            "#,
        ),
        r#"{"applyTime":60,"logical":60}"#
    );
}

#[test]
fn clamped_seek_settles_once_and_a_queued_target_still_chains() {
    let mut ctx = player_core_context();
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        const P = PlayerCore;
        const assigned = P.beginSourceAssignment(P.createLogicalSeekState(), 1, 100, 100);
        const metadata = P.metadataSeekDecision(assigned, 1, 100);
        const issued = P.beginLogicalSeek(metadata.state, metadata.applyTime);
        const clamped = P.seekedDecision(issued, 1, 99.82, 100);
        const queued = P.requestLogicalSeek(issued, 50, 100);
        const chain = P.seekedDecision(queued, 1, 99.82, 100);
        const landed = P.seekedDecision(P.beginLogicalSeek(chain.state, chain.applyTime), 1, 50, 100);
        const immediate = P.reconcileImmediateSeek(issued, 99.82, false);
        return [clamped.applyTime, clamped.state.targetTime,
          P.logicalPlaybackTime(clamped.state, 99.82, 100),
          chain.applyTime, chain.state.targetSource, landed.state.targetTime,
          immediate.targetTime, immediate.targetSource, immediate.issuedTargetTime,
          P.reconcileImmediateSeek(issued, 99.82, true) === issued];
      })()
    "#), r#"[null,null,99.82,50,"user",null,null,null,null,true]"#);
}

#[test]
fn immediate_video_seek_samples_the_landed_time_before_waking_sidecars() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
        var duration = 100, clipDuration = () => duration, landed = 0, events = [];
        var video = {
          seeking: false,
          get currentTime() { return landed; },
          set currentTime(value) { landed = Math.max(0.2, Math.min(value, 99.82)); events.push(['assign', value]); },
          addEventListener(type, callback) { this[type] = callback; },
          removeEventListener(type, callback) { if (this[type] === callback) delete this[type]; },
        };
        var $ = () => ({});
        var currentClip = { path: 'clip.mp4' }, currentReviewMediaPath;
        var convertFileSrc = path => path;
        var dispatchReviewAudioOutput = e => events.push([e.type, reviewPlayheadTime()]);
    "#)).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/review-player.js");
    ctx.eval(Source::from_bytes(&fs::read_to_string(path).unwrap())).unwrap();
    ctx.eval(Source::from_bytes("clearReviewAudioSidecars = () => {};")).unwrap();
    assert_eq!(eval_json(&mut ctx, r#"
        (() => {
          assignReviewVideoSource(currentClip.path);
          events = [];
          video.loadedmetadata();
          reviewSeekState = PlayerCore.requestLogicalSeek(reviewSeekState, 100, duration);
          seekReviewVideo(100);
          return [events, reviewSeekState.targetTime, reviewSeekState.targetSource];
        })()
    "#), r#"[[["assign",0],["videoMetadata",0.2],["videoSeekStart",100],["assign",100],["videoSeeked",99.82]],null,null]"#);
}

#[test]
fn review_source_removes_pending_metadata_listeners_on_switch_error_and_release() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var currentClip = { path: 'clip.mp4' }, currentReviewMediaPath;
      var clipDuration = () => 60, convertFileSrc = path => path, $ = () => ({});
      var dispatchReviewAudioOutput = () => {};
      var clearGroupPlaybackPreload = () => {};
      var listeners = { loadedmetadata: new Set(), error: new Set() };
      var video = {
        currentTime: 0, duration: 60,
        addEventListener(type, fn) { listeners[type].add(fn); },
        removeEventListener(type, fn) { listeners[type].delete(fn); },
        load() {}, removeAttribute() {},
      };
    "#)).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/review-player.js"))).unwrap();
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        clearReviewAudioSidecars = () => {};
        const seen = [];
        video.addEventListener('loadedmetadata', () => seen.push('global'));
        const load = (path) => assignReviewVideoSource(path, { onLoadedMetadata: () => seen.push(path) });
        load('first.mp4');
        load('second.mp4');
        const afterSwitch = listeners.loadedmetadata.size;
        for (const fn of [...listeners.loadedmetadata]) fn();
        load('broken.mp4');
        for (const fn of [...listeners.error]) fn();
        const afterError = listeners.loadedmetadata.size;
        load('released.mp4');
        releaseReviewVideoSource();
        return [afterSwitch, seen, afterError, listeners.loadedmetadata.size];
      })()
    "#), r#"[2,["global","second.mp4"],1,1]"#);
}

#[test]
fn review_audio_reports_restore_saved_selection_only_for_the_current_source() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var currentClip = { path: 'clip.mp4', markers: {} };
      var reviewAudioOutputState = { source: { generation: 2 } };
      var currentReviewAudioTrackIds = ['mic', 'system'], currentReviewAudioKey, selectedAudioTrackIds;
      var clipAudioTracks = () => [], audioSelectionKey = (_, ids) => ids.join('+');
      var setDeckStatus = () => {}, renderAudioTrackPanel = () => {};
      var retry, setDeckStatusAction = (_, fn) => { retry = fn; };
      var ensureFfmpegRuntime = async (fn) => fn();
      var saves = [], previews = 0, timerRefreshes = 0;
      var selectedAudioTrackIdsForClip = () => [...selectedAudioTrackIds];
      var queueAudioSelectionSave = (clip, ids) => {
        clip.markers.selected_audio_track_ids = [...ids];
        saves.push([clip.path, [...ids]]);
      };
    "#)).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/review-player.js"))).unwrap();
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        clearReviewAudioDriftTimer = () => {};
        refreshReviewAudioDriftTimer = () => { timerRefreshes++; };
        requestSelectedAudioPreview = () => { previews++; };
        reviewSourceGeneration = 2;
        const report = { clipPath: 'clip.mp4', sourceGeneration: 2, trackIds: ['new'] };
        const failures = ['requestFailed', 'ffmpegMissing', 'rollback'];
        for (const kind of failures) {
          onReviewAudioReport({ ...report, kind, clipPath: 'other.mp4' });
          onReviewAudioReport({ ...report, kind, sourceGeneration: 1 });
        }
        const staleSaves = saves.length;
        onReviewAudioReport({ ...report, kind: 'requestFailed' });
        onReviewAudioReport({ ...report, kind: 'ffmpegMissing' });
        selectedAudioTrackIds = new Set([...selectedAudioTrackIds].reverse());
        retry();
        const installed = [...selectedAudioTrackIds];
        onReviewAudioReport({ ...report, kind: 'rollback' });
        onReviewAudioReport({ ...report, kind: 'ffmpegMissing' });
        selectedAudioTrackIds = new Set(['user-changed']);
        retry();
        selectedAudioTrackIds = new Set();
        reviewAudioOutputState.source.generation = null;
        retry();
        return [staleSaves, saves, installed, previews, timerRefreshes,
          [...selectedAudioTrackIds], currentClip.markers.selected_audio_track_ids];
      })()
    "#), r#"[0,[["clip.mp4",["mic","system"]],["clip.mp4",["mic","system"]],["clip.mp4",["new"]],["clip.mp4",[]],["clip.mp4",[]]],["new"],1,3,[],[]]"#);
}

#[test]
fn clip_rename_does_not_release_a_new_source_and_restores_the_original_trim() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var currentClip = { path: 'first.mp4' }, renamePending = false;
      var trimStart = 3, trimEnd = 17, invokes = 0, releases = 0, restored = [], rejectRename;
      var video = { paused: true, ended: false, playbackRate: 1.5 };
      var isCloudOnlyReviewClip = () => false, $ = () => ({ value: 'new title' });
      var captureForegroundWork = () => 1, isForegroundWorkCurrent = (work) => work === 1;
      var setDeckStatus = () => {}, setNotice = () => {}, renderClips = () => {};
      var clearError = () => {}, setError = () => {};
      var afterNextPaint = () => Promise.resolve();
      var invoke = () => {
        invokes++;
        return invokes === 1 || invokes === 2
          ? new Promise((_, reject) => { rejectRename = reject; })
          : Promise.resolve({});
      };
    "#)).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/review-player.js"))).unwrap();
    eval(&mut ctx, r#"
      reviewPlayheadTime = () => 12;
      releaseVideoFileHandle = async () => { releases++; return ++reviewSourceGeneration; };
      applyRenamedClip = (clip) => clip;
      setReviewVideoSource = (path, options) => restored.push([path, options]);
      requestSelectedAudioPreview = () => {};
      var save = () => saveClipRename({ preventDefault() {} }).catch((error) => { throw error; });
      save();
    "#);
    ctx.run_jobs().unwrap();
    eval(&mut ctx, r#"
      currentClip = { path: 'second.mp4' };
      reviewSourceGeneration++;
      rejectRename('os error 5');
    "#);
    ctx.run_jobs().unwrap();
    assert_eq!(eval_json(&mut ctx, "[invokes, releases, restored]"), "[1,0,[]]");
    eval(&mut ctx, "save(); trimStart = 0; trimEnd = 60;");
    ctx.run_jobs().unwrap();
    eval(&mut ctx, "rejectRename('os error 5');");
    ctx.run_jobs().unwrap();
    assert_eq!(
        eval_json(&mut ctx, "[releases, restored]"),
        r#"[1,[["second.mp4",{"resumeTime":12,"shouldResume":false,"rate":1.5,"trimRange":{"start":3,"end":17}}]]]"#
    );
}

#[test]
fn review_title_rename_refreshes_foreground_gallery_after_leaving_review() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(include_str!("../ui/window-lifecycle-core.js")))
        .unwrap();
    ctx.eval(Source::from_bytes(r#"
      var currentClip, clipsCache, lifecycle, resolveRename, effects;
      var renamePending = false, trimStart = 0, trimEnd = 60;
      var video = { paused: true, ended: false, playbackRate: 1 };
      var fields = {}, $ = (id) => fields[id] ??= {};
      var isCloudOnlyReviewClip = () => false;
      var captureForegroundWork = () => WindowLifecycleCore.captureWork(lifecycle);
      var isForegroundWorkCurrent = (work) => WindowLifecycleCore.isWorkCurrent(lifecycle, work);
      var setLifecycle = (backgrounded, revision) => {
        lifecycle = WindowLifecycleCore.applySnapshot(lifecycle, { backgrounded, revision }).state;
      };
      var setDeckStatus = (message) => effects.push(['deck', message]);
      var setNotice = (message) => effects.push(['notice', message]);
      var clearError = () => {};
      var renderClips = () => effects.push(['gallery', clipsCache[0].title]);
      var replaceClipInCache = (path, renamed) => {
        clipsCache = clipsCache.map((clip) => PlayerCore.sameClipPath(clip.path, path) ? renamed : clip);
      };
      var replaceCloudRecordPath = () => {};
      var clipDisplayTitle = (clip) => clip.title, clipDuration = () => 0;
      var fmtMegabytes = () => '';
      var afterNextPaint = async () => {};
      var invoke = () => new Promise((resolve) => { resolveRename = resolve; });
    "#)).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/review-player.js"))).unwrap();
    for (scenario, change, expected) in [
        ("switched clips", "currentClip = { path: 'other.mp4' };", r#"[["gallery","new title"]]"#),
        ("closed review", "currentClip = null;", r#"[["gallery","new title"]]"#),
        ("went to background", "setLifecycle(true, 2); currentClip = null;", "[]"),
    ] {
        eval(&mut ctx, r#"
          lifecycle = WindowLifecycleCore.initialState();
          setLifecycle(false, 1);
          currentClip = { path: 'source.mp4', title: 'old title' };
          clipsCache = [currentClip];
          effects = [];
          $('rename-input').value = 'new title';
          reviewPlayheadTime = () => 0;
          saveClipRename({ preventDefault() {} });
        "#);
        ctx.run_jobs().unwrap();
        eval(&mut ctx, change);
        eval(&mut ctx, r#"
          reviewSourceGeneration++;
          var nextClip = currentClip;
          $('rename-input').value = 'next edit';
          effects = [];
          resolveRename({ title: 'new title' });
        "#);
        ctx.run_jobs().unwrap();
        assert_eq!(eval_json(&mut ctx, "effects"), expected, "{scenario}");
        assert_eq!(
            eval_json(&mut ctx, "[clipsCache[0].title, currentClip === nextClip, $('rename-input').value]"),
            r#"["new title",true,"next edit"]"#,
            "{scenario}"
        );
    }
}

#[test]
fn original_copy_ignores_a_failed_audio_preference_save() {
    let mut ctx = player_core_context();
    eval(&mut ctx, r#"
      var currentClip = {path:"clip.mp4"}, copies = [], errors = [];
      var isCloudOnlyReviewClip = () => false, captureForegroundWork = () => 1;
      var $ = () => ({}), isForegroundWorkCurrent = () => true;
      var clearError = () => {}, setDeckStatus = () => {};
      var setError = e => errors.push(e), setNotice = () => {};
      var selectedAudioTrackIdsForClip = () => [], clipAudioTracks = () => [];
      var flushAudioSelectionSave = async () => { throw Error("disk full"); };
      var invoke = async (cmd, args) => copies.push(args.request.original);
    "#);
    for source in [include_str!("../ui/review-player.js"), include_str!("../ui/review-clips.js")] {
        ctx.eval(Source::from_bytes(source)).unwrap();
    }
    eval(&mut ctx, "copyClipToClipboard(null, currentClip, true);");
    ctx.run_jobs().unwrap();
    assert_eq!(eval_json(&mut ctx, "[copies,errors]"), "[[true],[]]");
}

#[test]
fn upload_only_requires_a_saved_selection_when_tracks_are_implicit() {
    let mut ctx = Context::default();
    let cloud = include_str!("../ui/cloud.js");
    ctx.eval(Source::from_bytes(&cloud[cloud.find("async function uploadClipToCloud(").unwrap()..])).unwrap();
    eval(&mut ctx, r#"
      var calls = [], failures = [], clip = {path:"clip.mp4"};
      var cloudConnected = () => true, cloudAccountIdentity = () => ({});
      var cloudAccountKey = () => "active", CloudCore = {accountKey: cloudAccountKey};
      var setDeckStatus = () => {}, setNotice = () => {}, clearError = () => {}, renderClips = () => {};
      var setError = e => failures.push(e), cloudSettings = () => ({default_visibility:"private"});
      var flushAudioSelectionSave = async () => { throw Error("disk full"); };
      var invoke = (cmd, args) => new Promise(() => calls.push(args.request.audioTrackIds));
      uploadClipToCloud(clip, {title:"implicit"});
      uploadClipToCloud(clip, {title:"silent", audioTrackIds:[]});
      uploadClipToCloud(clip, {title:"output", audioTrackIds:["output"]});
    "#);
    ctx.run_jobs().unwrap();
    assert_eq!(eval_json(&mut ctx, "calls"), r#"[[],["output"]]"#);
    assert_eq!(eval_json(&mut ctx, "failures"), r#"["Error: disk full"]"#);
}

#[test]
fn superseded_review_copy_cannot_clear_the_newer_copy_feedback() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var currentClip = { path: 'clip.mp4' }, elements = {}, status = '', notice = '', copies = [];
      var $ = (id) => elements[id] ??= {};
      var isCloudOnlyReviewClip = () => false;
      var captureForegroundWork = () => 1, isForegroundWorkCurrent = (work) => work === 1;
      var setDeckStatus = (value) => { status = value; }, setNotice = (value) => { notice = value; };
      var clearError = () => {};
      var selectedAudioTrackIdsForClip = () => [], clipAudioTracks = () => [];
      var flushAudioSelectionSave = async () => {};
      var invoke = () => new Promise((resolve, reject) => copies.push({ resolve, reject }));
    "#)).unwrap();
    for source in [include_str!("../ui/review-player.js"), include_str!("../ui/review-clips.js")] {
        ctx.eval(Source::from_bytes(source)).unwrap();
    }
    eval(&mut ctx, "copyClipToClipboard(null); copyClipToClipboard(null);");
    ctx.run_jobs().unwrap();
    eval(&mut ctx, "copies[0].reject('shareable clipboard export cancelled');");
    ctx.run_jobs().unwrap();
    assert_eq!(
        eval_json(&mut ctx, "[status, $('copy-clip').disabled]"),
        r#"["Preparing shareable clip…",true]"#
    );
    eval(&mut ctx, "copies[1].resolve();");
    ctx.run_jobs().unwrap();
    assert_eq!(
        eval_json(&mut ctx, "[status, notice, $('copy-clip').disabled]"),
        r#"["Shareable clip copied","Shareable clip copied",false]"#
    );
}

#[test]
fn finished_export_refreshes_the_foreground_library_after_leaving_review() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(include_str!("../ui/window-lifecycle-core.js")))
        .unwrap();
    ctx.eval(Source::from_bytes(r#"
      var currentClip, lifecycle, clipsCache, resolveExport, result, effects;
      var button = {}, clearError = () => {};
      var $ = () => ({});
      var captureForegroundWork = () => WindowLifecycleCore.captureWork(lifecycle);
      var isForegroundWorkCurrent = (work) => WindowLifecycleCore.isWorkCurrent(lifecycle, work);
      var setDeckStatus = (message) => effects.push(['deck', message]);
      var setDeckStatusAction = (label) => effects.push(['action', label]);
      var afterNextPaint = async () => {}, flushAudioSelectionSave = async () => {};
      var invoke = () => new Promise((resolve) => { resolveExport = resolve; });
      var invalidateLocalClipsRefresh = () => {};
      var renderClips = () => effects.push(['gallery', ...clipsCache.map((clip) => clip.path)]);
      var refreshStorage = async (work) => effects.push(['storage', isForegroundWorkCurrent(work)]);
    "#)).unwrap();
    for source in [include_str!("../ui/review-player.js"), include_str!("../ui/review-clips.js")] {
        ctx.eval(Source::from_bytes(source)).unwrap();
    }
    for (scenario, change, expected_effects) in [
        ("switched clips", "currentClip = { path: 'other.mp4' };", r#"[["gallery","export.mp4"],["storage",true]]"#),
        ("closed review", "currentClip = null;", r#"[["gallery","export.mp4"],["storage",true]]"#),
        ("went to background", "setLifecycle(true, 2); currentClip = null;", "[]"),
    ] {
        eval(&mut ctx, r#"
          var setLifecycle = (backgrounded, revision) => {
            lifecycle = WindowLifecycleCore.applySnapshot(lifecycle, { backgrounded, revision }).state;
          };
          lifecycle = WindowLifecycleCore.initialState();
          setLifecycle(false, 1);
          currentClip = { path: 'source.mp4' };
          clipsCache = [];
          effects = [];
          button.disabled = false;
          result = null;
          exportRangeAsClip(2, 6, { button }).then((value) => { result = value; });
        "#);
        ctx.run_jobs().unwrap();
        eval(&mut ctx, change);
        eval(&mut ctx, r#"
          reviewSourceGeneration++;
          effects = [];
          resolveExport({ path: 'export.mp4', name: 'export.mp4' });
        "#);
        ctx.run_jobs().unwrap();
        assert_eq!(eval_json(&mut ctx, "effects"), expected_effects, "{scenario}");
        assert_eq!(
            eval_json(&mut ctx, "[result?.path, clipsCache[0]?.path, button.disabled]"),
            r#"["export.mp4","export.mp4",true]"#,
            "{scenario}"
        );
    }
}

#[test]
fn group_picker_exports_its_original_range_once_and_rejects_retargeting() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var nodes = {}, exports = [], resolveExport;
      var currentClip = { path: "source.mp4" }, clipsCache = [];
      var trimStart = 2, trimEnd = 6, reviewSourceGeneration = 1;
      var document = { createElement: () => ({}) };
      var $ = (id) => nodes[id] ??= {
        open: false, value: "", textContent: "",
        replaceChildren() {}, appendChild() {}, focus() {},
        showModal() { this.open = true; }, close() { this.open = false; },
      };
      var exportRangeAsClip = (start, end, { button, sourceClip }) => {
        exports.push([start, end, sourceClip?.path || currentClip.path]);
        if (button) button.disabled = true;
        return new Promise(resolve => { resolveExport = resolve; });
      };
    "#)).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/library.js"))).unwrap();
    eval(&mut ctx, r#"
      openGroupPicker();
      trimStart = 3;
      trimEnd = 7;
      $("group-picker-name").value = "Highlights";
      submitGroupPicker();
      closeGroupPicker();
      openGroupPicker();
      var reopened = [$("group-picker-confirm").disabled, $("group-picker-status").textContent];
      $("group-picker-name").value = "Another group";
      submitGroupPicker();
    "#);
    assert_eq!(eval_json(&mut ctx, "exports"), r#"[[2,6,"source.mp4"]]"#);
    assert_eq!(eval_json(&mut ctx, "reopened"), r#"[true,"Creating clip…"]"#);
    eval(&mut ctx, r#"resolveExport({ path: "export.mp4" });"#);
    ctx.run_jobs().unwrap();
    eval(&mut ctx, r#"
      openGroupPicker();
      currentClip = { path: "next.mp4" };
      reviewSourceGeneration++;
      $("group-picker-name").value = "Highlights";
      submitGroupPicker();
    "#);
    assert_eq!(eval_json(&mut ctx, r#"[exports.length, $("group-picker-dialog").open]"#), "[1,false]");
}

#[test]
fn cloud_review_download_cannot_replace_a_newer_open_request() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var reviewOpenGeneration = 0;
      var clipsCache = [], downloads = [], opened = [], notices = [], rejects = [];
      var elements = {}, $ = (id) => elements[id] ??= { textContent: "", hidden: true };
      var window = { setTimeout: () => 1, clearTimeout: () => {} };
      var captureForegroundWork = () => 1;
      var isForegroundWorkCurrent = () => true;
      var cloudAccountKey = () => "account";
      var setNotice = (message) => notices.push(message);
      var clearCloudDownloadNotice = () => {
        if (notices.at(-1) === "Downloading cloud clip…") setNotice("");
      };
      var openClip = (clip) => { reviewOpenGeneration++; opened.push(clip.path); };
      var invoke = () => new Promise((resolve, reject) => {
        downloads.push(resolve);
        rejects.push(reject);
      });
    "#)).unwrap();
    for source in [
        include_str!("../ui/feedback.js"),
        include_str!("../ui/cloud-core.js"),
        include_str!("../ui/cloud.js"),
    ] {
        ctx.eval(Source::from_bytes(source)).unwrap();
    }
    eval(&mut ctx, r#"
      cloudLocalClipForEntry = () => null;
      cloudClipAssetRequest = () => ({});
      cloudAccountKey = () => "account";
      openCloudEntryInApp({ remote_clip_id: "first" });
      openCloudEntryInApp({ remote_clip_id: "second" });
      downloads[1]({ path: "second.mp4" });
    "#);
    ctx.run_jobs().unwrap();
    eval(&mut ctx, r#"downloads[0]({ path: "first.mp4" });"#);
    ctx.run_jobs().unwrap();
    assert_eq!(eval_json(&mut ctx, "opened"), r#"["second.mp4"]"#);
    assert_eq!(eval_json(&mut ctx, "notices[0]"), r#""Downloading cloud clip…""#);
    eval(&mut ctx, r#"
      openCloudEntryInApp({ remote_clip_id: "third" });
      openClip({ path: "local.mp4" });
      downloads[2]({ path: "third.mp4" });
    "#);
    ctx.run_jobs().unwrap();
    assert_eq!(eval_json(&mut ctx, "opened"), r#"["second.mp4","local.mp4"]"#);
    eval(&mut ctx, r#"
      openCloudEntryInApp({ remote_clip_id: "failed" });
      rejects[3]("network unavailable");
    "#);
    ctx.run_jobs().unwrap();
    assert_eq!(
        eval_json(&mut ctx, r#"[$("error").textContent, $("error-detail").textContent, notices.at(-1)]"#),
        r#"["Clipline couldn’t play this cloud clip.","network unavailable",""]"#
    );
}

#[test]
fn settings_dirty_state_flushes_input_and_compares_icons_and_saved_fields() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(include_str!("../ui/settings.js"))).unwrap();
    eval(&mut ctx, r#"
      var timer, nextForm;
      var setTimeout = (callback) => { timer = callback; return 1; };
      var clearTimeout = () => { timer = null; };
      var currentSettings = null, settingsDraft;
      readSettings = () => nextForm;
      syncSettingsDirtyState = () => {};
      var game = { id: "game", icon: "A".repeat(262144) };
      settingsIndicatorBaseline = { hotkey: "F6", games: { custom_games: [game], ignored_steam_games: [10] } };
      settingsDraft = { hotkey: "F6", games: { custom_games: [{ ...game }] } };
      var clean = !settingsHaveUnsavedChanges();
      nextForm = { ...settingsDraft, hotkey: "F8" };
      if (typeof scheduleSettingsDraftSync === "function") scheduleSettingsDraftSync();
      var flushed = settingsHaveUnsavedChanges() && settingsDraft.hotkey === "F8" && timer === null;
      settingsDraft = { hotkey: "F6", games: { custom_games: [{ ...game, icon: game.icon.slice(1) + "B" }] } };
      var changedIcon = settingsHaveUnsavedChanges();
    "#);
    assert_eq!(eval_json(&mut ctx, "[clean, flushed, changedIcon]"), "[true,true,true]");
}

#[test]
fn timeline_math_handles_unmeasured_width_and_unknown_duration() {
    let mut ctx = player_core_context();
    assert_eq!(eval_json(&mut ctx, r#"
        [PlayerCore.timelineTime(100, 100, 0, 60), PlayerCore.timelineTime(100, 100, -5, 60),
         PlayerCore.fmtDur(-1), PlayerCore.fmtTenths(-1), PlayerCore.trimDrag('out', 5, 0, 0, 0)]
    "#), r#"[0,0,"0:00","0:00.0",{"start":0,"end":0}]"#);
}

#[test]
fn indexed_plays_match_a_linear_scan_with_intervals_and_point_events() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, r#"
      (() => {
        const large = Array.from({length: 500}, (_, i) => ({
          t_start_s: i * 2, t_end_s: i * 2 + (i % 7 === 0 ? 30 : 1),
        })).reverse();
        for (const raw of [[], [{t_start_s: 8}], [
          {t_start_s: 1, t_end_s: 9}, {t_start_s: 3, t_end_s: 4},
          {t_start_s: 3, t_end_s: 6}, {t_start_s: 5, t_end_s: 5},
        ], large]) {
          const plays = Object.freeze(PlayerCore.normalizedPlays(raw));
          for (const play of plays) Object.freeze(play);
          const samples = plays.length > 100 ? plays.filter((_, index) => index % 13 === 0) : plays;
          for (const {start, end} of [{start: 0, end: 1000}, ...samples]) {
            for (const time of [start - .06, start - .01, start, start + .01, end, end + .06]) {
              let wanted = -1;
              plays.forEach((play, index) => {
                if (play.hasEnd ? time >= play.start && time <= play.end : Math.abs(time - play.start) <= .05) wanted = index;
              });
              if (PlayerCore.playActiveIndex(plays, time, -1, true) !== wanted) return false;
            }
          }
        }
        const markers = Array.from({length: 500}, (_, i) => ({t_s: Math.floor(i / 2)}));
        return markers.every(({t_s}) => PlayerCore.gameEventActiveIndex(markers, t_s - .01) === t_s * 2 + 1);
      })()
    "#), "true");
}

#[test]
fn rebuilt_play_rail_clears_the_previous_timeline_selection() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var $ = () => ({hidden: false});
      var playActiveIndex = PlayerCore.playActiveIndex;
      var plays = PlayerCore.normalizedPlays([
        {t_start_s: 1, t_end_s: 10}, {t_start_s: 11, t_end_s: 20},
      ]);
      var normalizedReviewPlays = () => plays;
      var item = active => ({
        active, scrolled: 0, current: String(active),
        classList: {},
        setAttribute(name, value) { if (name === 'aria-current') this.current = value; },
        scrollIntoView() { this.scrolled++; },
      });
      var makeItem = active => {
        const node = item(active);
        node.classList.toggle = (_, value) => { node.active = value; };
        return node;
      };
      var oldBlock = makeItem(true), newBlock = makeItem(false), newRow = makeItem(false);
      var timelinePlayBlocks = new Map([[0, oldBlock], [1, newBlock]]);
      var activeTimelinePlayIndex = 0, dragging = 'scrub';
    "#)).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/library-rails.js");
    ctx.eval(Source::from_bytes(&fs::read_to_string(path).unwrap())).unwrap();
    ctx.eval(Source::from_bytes(r#"
      gamePlayRows = [makeItem(false), newRow];
      syncGamePlayRail(12, {force: true});
    "#)).unwrap();
    assert_eq!(eval_json(&mut ctx, "[oldBlock.active, oldBlock.current, newBlock.active, newRow.current, newRow.scrolled]"), r#"[false,"false",true,"true",0]"#);
}

#[test]
fn timeline_time_maps_pointer_x_to_clip_time() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.timelineTime(150, 100, 200, 10)"),
        "2.5"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.timelineTime(50, 100, 200, 10)"),
        "0"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.timelineTime(400, 100, 200, 10)"),
        "10"
    );
}

#[test]
fn resolve_trim_clamps_and_keeps_minimum_gap() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.resolveTrim(2, 8, 10)"),
        r#"{"start":2,"end":8}"#
    );
    // Non-finite inputs fall back to the full clip.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.resolveTrim(NaN, NaN, 10)"),
        r#"{"start":0,"end":10}"#
    );
    // Inverted bounds push the out point forward by the minimum gap.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.resolveTrim(5, 3, 10)"),
        r#"{"start":5,"end":5.1}"#
    );
    // At end-of-clip the gap is taken from the in point instead.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.resolveTrim(12, 0, 10)"),
        r#"{"start":9.9,"end":10}"#
    );
    // Zero-duration (metadata not loaded yet) stays sane.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.resolveTrim(0, 0, 0)"),
        r#"{"start":0,"end":0}"#
    );
}

#[test]
fn trim_drag_keeps_handles_apart() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.trimDrag('in', 9.95, 2, 10, 10)"),
        r#"{"start":9.9,"end":10}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.trimDrag('out', 1, 2, 8, 10)"),
        r#"{"start":2,"end":2.1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.trimDrag('in', 4, 2, 10, 10)"),
        r#"{"start":4,"end":10}"#
    );
}

#[test]
fn slide_trim_moves_the_selection_and_clamps() {
    let mut ctx = player_core_context();
    // Mid-clip slide preserves the length.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.slideTrim(10, 30, 15, 100)"),
        r#"{"start":15,"end":35}"#
    );
    // Sliding past either end clamps while keeping the length.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.slideTrim(70, 90, 95, 100)"),
        r#"{"start":80,"end":100}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.slideTrim(10, 30, -5, 100)"),
        r#"{"start":0,"end":20}"#
    );
}

#[test]
fn trim_summary_reports_range_and_length() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.trimSummary(2, 18.4)"),
        "keeps 0:02.0 \u{2013} 0:18.4 \u{b7} 16.4 s"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.trimSummary(0, 0)"),
        "keeps 0:00.0 \u{2013} 0:00.0 \u{b7} 0.0 s"
    );
}

#[test]
fn marker_navigation_skips_nearby_and_wraps() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        "const M = [{ t_s: 1 }, { t_s: 5 }, { t_s: 9 }];",
    ))
    .expect("define markers");
    assert_eq!(eval(&mut ctx, "PlayerCore.nextMarker(M, 4.9).t_s"), "5");
    // A marker within the epsilon of the playhead is "current", not "next".
    assert_eq!(eval(&mut ctx, "PlayerCore.nextMarker(M, 4.96).t_s"), "9");
    assert_eq!(eval(&mut ctx, "PlayerCore.nextMarker(M, 9.5).t_s"), "1");
    assert_eq!(eval(&mut ctx, "PlayerCore.prevMarker(M, 5).t_s"), "1");
    assert_eq!(eval(&mut ctx, "PlayerCore.prevMarker(M, 0.5).t_s"), "9");
    assert_eq!(eval_json(&mut ctx, "PlayerCore.nextMarker([], 0)"), "null");
    assert_eq!(eval_json(&mut ctx, "PlayerCore.prevMarker([], 0)"), "null");
}

#[test]
fn game_event_active_index_honors_clicked_event_during_lead_in() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        "const M = [{ t_s: 72 }, { t_s: 140 }, { t_s: 161 }];",
    ))
    .expect("define markers");
    assert_eq!(
        eval(&mut ctx, "PlayerCore.gameEventActiveIndex(M, 158)"),
        "1"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.gameEventActiveIndex(M, 158, 2)"),
        "2"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.gameEventActiveIndex(M, 161.2, 2)"),
        "2"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.gameEventActiveIndex(M, 158, 99)"),
        "1"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.gameEventActiveIndex([], 158, 2)"),
        "-1"
    );
}

#[test]
fn review_marker_filters_apply_per_surface_game_settings() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const REVIEW_SUMMARY = {
          player_name: 'Dain',
          champion_name: 'Nautilus',
          team: 'ORDER',
          participants: [
            { player_name: 'Dain', champion_name: 'Nautilus', team: 'ORDER' },
            { player_name: 'Ally Bot', champion_name: 'Ezreal', team: 'ORDER' },
            { player_name: 'Enemy Mid', champion_name: 'Ahri', team: 'CHAOS' },
            { player_name: 'Enemy Jungle', champion_name: 'Zed', team: 'CHAOS' }
          ]
        };
        const REVIEW_MARKERS = [
          { id: 'local-kill', kind: 'ChampionKill', actor: 'Dain', victim: 'Enemy Mid', involves_local_player: true },
          { id: 'local-assist', kind: 'ChampionAssist', actor: 'Ally Bot', victim: 'Enemy Mid', assisters: ['Dain'], involves_local_player: true },
          { id: 'local-death', kind: 'ChampionDeath', actor: 'Enemy Jungle', victim: 'Dain', involves_local_player: true },
          { id: 'team-kill', kind: 'ChampionKill', actor: 'Ally Bot', victim: 'Enemy Jungle', involves_local_player: false },
          { id: 'enemy-kill', kind: 'ChampionKill', actor: 'Enemy Mid', victim: 'Ally Bot', involves_local_player: false },
          { id: 'dragon', kind: 'DragonKill', actor: 'Ally Bot', involves_local_player: false },
          { id: 'herald', kind: 'HeraldKill', actor: 'Enemy Mid', involves_local_player: false },
          { id: 'turret', kind: 'TurretKilled', actor: 'Ally Bot', involves_local_player: false },
          { id: 'inhib', kind: 'InhibKilled', actor: 'Ally Bot', involves_local_player: false },
          { id: 'first-blood', kind: 'FirstBlood', actor: 'Dain', victim: 'Enemy Mid', involves_local_player: true },
          { id: 'noise', kind: 'MinionsSpawning', actor: '', involves_local_player: false }
        ];
        const REVIEW_SETTINGS = {
          enabled: true,
          match_events: {
            enabled: true,
            user_kills: true,
            user_deaths: true,
            user_assists: true,
            team_kills: false,
            team_deaths: false,
            enemy_kills: true,
            enemy_deaths: false,
            objectives: true,
            turrets: true
          },
          timeline_markers: {
            enabled: true,
            user_kills: false,
            user_deaths: true,
            user_assists: true,
            objectives: true,
            turrets: false
          }
        };
        "#,
    ))
    .expect("define review marker filter inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.reviewMatchEventMarkers(REVIEW_MARKERS, REVIEW_SUMMARY, REVIEW_SETTINGS).map(m => m.id)"
        ),
        r#"["local-kill","local-assist","local-death","enemy-kill","dragon","herald","turret","inhib"]"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.reviewTimelineMarkers(REVIEW_MARKERS, REVIEW_SUMMARY, REVIEW_SETTINGS).map(m => m.id)"
        ),
        r#"["local-assist","local-death","dragon","herald"]"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.reviewMatchEventMarkers(REVIEW_MARKERS, REVIEW_SUMMARY, { ...REVIEW_SETTINGS, enabled: false })"
        ),
        "[]"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.reviewTimelineMarkers(REVIEW_MARKERS, REVIEW_SUMMARY, { ...REVIEW_SETTINGS, timeline_markers: { ...REVIEW_SETTINGS.timeline_markers, enabled: false } })"
        ),
        "[]"
    );
}

#[test]
fn user_bookmarks_join_the_timeline_regardless_of_game_review_filters() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const GAME_MARKERS = [
          { t_s: 5, kind: 'DragonKill', actor: 'Dain' },
          { t_s: 40, kind: 'BaronKill', actor: 'Dain' }
        ];
        const BOOKMARKS = [{ t_s: 20 }, { t_s: 1 }];
        "#,
    ))
    .expect("fixtures evaluate");

    // Merged into one time-ordered list the timeline surfaces can consume.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.withBookmarks(GAME_MARKERS, BOOKMARKS).map(m => [m.t_s, m.kind])"
        ),
        r#"[[1,"Bookmark"],[5,"DragonKill"],[20,"Bookmark"],[40,"BaronKill"]]"#
    );
    // The whole point: a clip with no game, or with game review switched off,
    // still shows what the user marked by hand.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.withBookmarks(PlayerCore.reviewTimelineMarkers(GAME_MARKERS, null, { enabled: false }), BOOKMARKS).map(m => m.t_s)"
        ),
        "[1,20]"
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.withBookmarks([], [])"),
        "[]"
    );
    // Bookmarks get their own category, so no game's marker settings can hide
    // them and they never borrow a kill/objective color.
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerStyle('Bookmark').cls"),
        "bookmark"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.markerDigest(PlayerCore.withBookmarks([], BOOKMARKS))"
        ),
        "2 bookmarks"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "[PlayerCore.isBookmarkMarker({ kind: 'Bookmark' }), PlayerCore.isBookmarkMarker({ kind: 'DragonKill' }), PlayerCore.isBookmarkMarker(null)]"
        ),
        "[true,false,false]"
    );
}

#[test]
fn timeline_category_filters_keep_bookmarks_and_new_categories_under_the_selected_mode() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
      const markers = [
        { t_s: 2, kind: 'ChampionKill' },
        { t_s: 4, kind: 'ChampionDeath' },
        { t_s: 6, kind: 'Bookmark' },
        { t_s: 8, kind: 'DragonKill' },
        { t_s: 10, kind: 'BaronKill' },
        { t_s: 12, kind: 'RoundStart' }
      ];
      const presentation = {
        marker_kinds: { RoundStart: { category: 'round' } },
        marker_categories: { round: { plural: 'Rounds' } }
      };
      const filter = { defaultVisible: true, categories: new Map() };
      const visible = () => PlayerCore.filterTimelineMarkers(markers, filter, presentation);
      const options = () => PlayerCore.timelineMarkerOptions(markers, filter, presentation);
    "#,
    ))
    .unwrap();
    assert_eq!(eval(&mut ctx, "visible().length"), "6");
    assert_eq!(
        eval_json(
            &mut ctx,
            "options().map(o => [o.category, o.label, o.count, o.selected])"
        ),
        r#"[["kill","kills",1,true],["death","deaths",1,true],["bookmark","bookmarks",1,true],["objective","objectives",2,true],["round","Rounds",1,true]]"#
    );

    ctx.eval(Source::from_bytes("filter.categories.set('kill', false);"))
        .unwrap();
    assert_eq!(
        eval_json(&mut ctx, "visible().map(m => m.t_s)"),
        "[4,6,8,10,12]"
    );
    ctx.eval(Source::from_bytes("filter.defaultVisible = false; filter.categories.clear(); filter.categories.set('bookmark', true);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "visible().map(m => m.t_s)"), "[6]");
    assert_eq!(
        eval(&mut ctx, "options().length"),
        "5",
        "hidden categories remain available to select"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.nextMarker(visible(), 0).t_s"),
        "6"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.prevMarker(visible(), 15).t_s"),
        "6"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.editPoints(visible(), 0, 20, 20).map(p => p.t_s)"
        ),
        "[0,6,20]"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.snapCandidates(20, visible(), 0, 0, 20, null).includes(4)"
        ),
        "false"
    );

    // The same mode governs marker types encountered in the next clip.
    assert_eq!(eval_json(&mut ctx, "PlayerCore.filterTimelineMarkers([{t_s:1,kind:'ChampionAssist'},{t_s:3,kind:'Bookmark'}], filter).map(m => m.t_s)"), "[3]");
    ctx.eval(Source::from_bytes(
        "filter.categories.set('objective', true);",
    ))
    .unwrap();
    assert_eq!(eval_json(&mut ctx, "visible().map(m => m.t_s)"), "[6,8,10]");
    ctx.eval(Source::from_bytes("filter.categories.clear();"))
        .unwrap();
    assert_eq!(eval_json(&mut ctx, "visible()"), "[]");
    assert_eq!(eval(&mut ctx, "options().every(o => !o.selected)"), "true");
    ctx.eval(Source::from_bytes("filter.defaultVisible = true;"))
        .unwrap();
    assert_eq!(eval(&mut ctx, "visible().length"), "6");
    assert_eq!(
        eval(&mut ctx, "markers.length"),
        "6",
        "filtering never changes stored markers"
    );
}

#[test]
fn player_marker_controls_preserve_checkbox_focus_and_gallery_markers() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var currentClip = { markers: { markers: [{t_s:2,kind:'DragonKill'}], bookmarks: [{t_s:6}] } };
      var gamePluginSettings = {};
      var timelineMarkerFilter = { defaultVisible: true, categories: new Map() };
      var normalizeGameReviewSettings = PlayerCore.normalizeGameReviewSettings;
      var pluginPresentationForClip = () => null;
      var currentPluginPresentation = () => null;
      class Node {
        constructor() { this.children = []; this.dataset = {}; this.listeners = {}; this.attributes = {}; }
        setAttribute(name, value) { this.attributes[name] = value; }
        getAttribute(name) { return this.attributes[name]; }
        replaceChildren() { this.children = []; }
        append(...nodes) { this.children.push(...nodes); }
        appendChild(node) { this.append(node); }
        addEventListener(name, listener) { this.listeners[name] = listener; }
        querySelectorAll() { return this.children.flatMap(row => row.children.filter(node => node.type === 'checkbox')); }
        contains(node) { return node === this || node === this.summary || this.children.some(child => child.contains(node)); }
        querySelector() { return this.summary; }
        focus() { document.activeElement = this; }
      }
      const fields = Object.fromEntries(['timeline-marker-panel','timeline-marker-list','timeline-marker-summary',
        'timeline-markers-visibility','timeline-markers-bookmarks','audio-track-panel','audio-track-list',
        'review-viewer','gallery-view','settings-page','first-run-setup','clip-context-menu',
        'capture-region-menu'].map(id => [id,new Node()]));
      for (const id of ['first-run-setup','clip-context-menu','capture-region-menu']) fields[id].hidden = true;
      var $ = id => fields[id];
      var video = new Node();
      var document = { listeners: {}, createElement: () => new Node(), querySelector: () => null,
        addEventListener(name, listener, capture) { this.listeners[name] = {listener,capture}; } };
    "#)).unwrap();
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let app = fs::read_to_string(ui.join("app-core.js")).unwrap();
    let start = app.find("function rawClipMarkers(").unwrap();
    let end = app.find("function clipPlays(").unwrap();
    ctx.eval(Source::from_bytes(&app[start..end])).unwrap();
    let timeline = fs::read_to_string(ui.join("review-timeline.js")).unwrap();
    ctx.eval(Source::from_bytes(&timeline)).unwrap();
    ctx.eval(Source::from_bytes(
        "renderMarkers = renderTimelineMarkerPanel;",
    ))
    .unwrap();
    let main = fs::read_to_string(ui.join("main.js")).unwrap();
    let start = main
        .find("$(\"timeline-marker-list\").addEventListener")
        .unwrap();
    let end = main
        .find("$(\"review-side-rail-toggle\").addEventListener")
        .unwrap();
    ctx.eval(Source::from_bytes(&main[start..end])).unwrap();

    ctx.eval(Source::from_bytes(r#"
      renderMarkers();
      const {clipMarkers: unfiltered, timelineMarkers: initialMarkers} = timelineMarkerData();
      const checkbox = fields['timeline-marker-list'].querySelectorAll()[0];
      checkbox.checked = false;
      fields['timeline-marker-list'].listeners.change({target:checkbox});
    "#)).unwrap();
    assert_eq!(eval(&mut ctx, r#"
      timelineMarkerData().clipMarkers === unfiltered &&
      timelineMarkerData().timelineMarkers !== initialMarkers &&
      timelineMarkerData().timelineMarkers === timelineMarkerData().timelineMarkers
    "#), "true", "filter changes invalidate only the filtered marker list");
    assert_eq!(
        eval(
            &mut ctx,
            "fields['timeline-marker-list'].querySelectorAll()[0] === checkbox"
        ),
        "true"
    );
    assert_eq!(
        eval_json(&mut ctx, "timelineMarkers().map(m => m.kind)"),
        r#"["Bookmark"]"#
    );
    assert_eq!(
        eval(&mut ctx, "clipMarkers().length"),
        "2",
        "gallery accessor is independent of player selection"
    );
    assert_eq!(eval(&mut ctx, "fields['timeline-markers-visibility'].getAttribute('aria-pressed')"), "true", "partial selection is still visible");
    ctx.eval(Source::from_bytes(
        "fields['timeline-markers-visibility'].listeners.click();",
    ))
    .unwrap();
    assert_eq!(eval(&mut ctx, "timelineMarkers().length"), "0");
    assert_eq!(eval(&mut ctx, "fields['timeline-markers-visibility'].getAttribute('aria-pressed')"), "false");
    assert_eq!(
        eval(&mut ctx, "fields['timeline-marker-panel'].hidden"),
        "false",
        "Hide all must leave the restore controls available"
    );
    ctx.eval(Source::from_bytes(
        "fields['timeline-markers-visibility'].listeners.click();",
    ))
    .unwrap();
    assert_eq!(eval(&mut ctx, "timelineMarkers().length"), "2");
    ctx.eval(Source::from_bytes("fields['timeline-markers-bookmarks'].listeners.click(); currentClip = {markers:{markers:[{t_s:1,kind:'ChampionAssist',involves_local_player:true}],bookmarks:[{t_s:3}]}}; renderMarkers();")).unwrap();
    assert_eq!(eval(&mut ctx, "timelineMarkerData().clipMarkers !== unfiltered"), "true");
    assert_eq!(
        eval_json(&mut ctx, "timelineMarkers().map(m => m.kind)"),
        r#"["Bookmark"]"#
    );
    assert_eq!(eval(&mut ctx, "clipMarkers().length"), "2");
    assert_eq!(eval(&mut ctx, "fields['timeline-markers-bookmarks'].getAttribute('aria-pressed')"), "true");
    ctx.eval(Source::from_bytes("fields['timeline-markers-bookmarks'].listeners.click();")).unwrap();
    assert_eq!(eval(&mut ctx, "timelineMarkers().length"), "2", "bookmark shortcut toggles back to all");
    assert_eq!(eval(&mut ctx, "fields['timeline-markers-bookmarks'].getAttribute('aria-pressed')"), "false");
    ctx.eval(Source::from_bytes("fields['timeline-marker-panel'].open = true; fields['audio-track-panel'].open = true; document.listeners.pointerdown.listener({target:new Node()});")).unwrap();
    assert_eq!(eval(&mut ctx, "fields['timeline-marker-panel'].open"), "false");
    assert_eq!(eval(&mut ctx, "fields['audio-track-panel'].open"), "false");
    assert_eq!(eval(&mut ctx, "document.listeners.pointerdown.capture"), "true", "dismiss before a timeline pin stops propagation");
    ctx.eval(Source::from_bytes("currentClip = null; fields['timeline-marker-panel'].open = true; fields['audio-track-panel'].open = true; syncSettingsModalBackground = () => {}; updateViews();")).unwrap();
    assert_eq!(eval(&mut ctx, "fields['timeline-marker-panel'].open"), "false", "hidden review controls must not consume gallery Escape");
    assert_eq!(eval(&mut ctx, "fields['audio-track-panel'].open"), "false");

    // Exercise the real shortcut handler after Escape returns focus to the summary.
    let start = main.find("document.addEventListener(\"keydown\", (ev) => {").unwrap();
    let end = main.find("function maybeWarnElevatedGame(").unwrap();
    ctx.eval(Source::from_bytes(&main[start..end])).unwrap();
    ctx.eval(Source::from_bytes(r#"
      var keyIntent = PlayerCore.keyIntent;
      var keyDefersToFocusedControl = PlayerCore.keyDefersToFocusedControl;
      var reviewMoreMenuOpen = () => false, markerClusterMenuOpen = () => false;
      var simpleTrimMode = false;
      var setSimpleTrimMode = (on) => { simpleTrimMode = on; };
      var selectMode = false;
      var selectedClipPaths = new Map();
      var hideClipContextMenu = () => { fields['clip-context-menu'].hidden = true; };
      var hideRegionMenu = () => { fields['capture-region-menu'].hidden = true; };
      noteActivity = () => {};
      reviewFullscreenActive = () => false;
      closeReview = () => { currentClip = null; updateViews(); };
      var lastSeek = 0;
      seekBy = delta => { lastSeek = delta; };
      var panel;
      var key = code => {
        const event = {code,target:panel.summary,preventDefault(){this.prevented=true;}};
        document.listeners.keydown.listener(event);
        return event;
      };
    "#)).unwrap();
    for panel_id in ["timeline-marker-panel", "audio-track-panel"] {
        ctx.eval(Source::from_bytes(&format!("panel = fields['{panel_id}'];"))).unwrap();
        ctx.eval(Source::from_bytes(r#"
      panel.summary = new Node();
      panel.summary.tagName = 'SUMMARY';
      panel.append(fields['timeline-marker-list']);
      currentClip = {markers:{bookmarks:[{t_s:3}]}};
      updateViews();
      panel.open = true;
      key('Escape');
        "#)).unwrap();
        assert_eq!(eval(&mut ctx, "panel.open"), "false");
        assert_eq!(eval(&mut ctx, "document.activeElement === panel.summary"), "true");
        assert_eq!(eval(&mut ctx, "key('Space').prevented === undefined"), "true", "summary activation stays native");
        ctx.eval(Source::from_bytes("key('ArrowRight');")).unwrap();
        assert_eq!(eval(&mut ctx, "lastSeek"), "5", "player shortcuts resume when the menu is closed");
        ctx.eval(Source::from_bytes("panel.open = true; lastSeek = 0; key('ArrowRight');")).unwrap();
        assert_eq!(eval(&mut ctx, "lastSeek"), "0", "open menu keeps its keyboard behavior");
        ctx.eval(Source::from_bytes("key('Escape'); key('Escape');")).unwrap();
        assert_eq!(eval(&mut ctx, "currentClip === null"), "true", "a second Escape closes review");
    }
    // Space/Enter on a focused button must activate it natively, not toggle playback;
    // coarse seek keys still work from a focused button.
    ctx.eval(Source::from_bytes(r#"
      currentClip = {duration_s: 60};
      var buttonKey = code => {
        const event = {code, target: {tagName: 'BUTTON', getAttribute: () => null}, preventDefault() { this.prevented = true; }};
        document.listeners.keydown.listener(event);
        return event;
      };
      var toggles = 0;
      togglePlay = () => { toggles += 1; };
      lastSeek = 0;
    "#)).unwrap();
    assert_eq!(eval(&mut ctx, "buttonKey('Space').prevented === undefined && toggles === 0"), "true", "Space on a button stays native");
    assert_eq!(eval(&mut ctx, "buttonKey('Enter').prevented === undefined && toggles === 0"), "true", "Enter on a button stays native");
    ctx.eval(Source::from_bytes("buttonKey('ArrowRight');")).unwrap();
    assert_eq!(eval(&mut ctx, "lastSeek"), "5", "seek keys still work with a button focused");
    ctx.eval(Source::from_bytes("document.listeners.keydown.listener({code: 'Space', target: {tagName: 'DIV', getAttribute: () => null}, preventDefault() {}});")).unwrap();
    assert_eq!(eval(&mut ctx, "toggles"), "1", "Space elsewhere still toggles playback");
    ctx.eval(Source::from_bytes("currentClip = null;")).unwrap();
    // Escape steps back one level: Trim mode ends first (the range is kept by
    // setSimpleTrimMode), and only the next Escape closes the clip.
    ctx.eval(Source::from_bytes(
        "panel = fields['audio-track-panel']; panel.open = false; currentClip = {duration_s:60}; simpleTrimMode = true; key('Escape');",
    ))
    .unwrap();
    assert_eq!(eval(&mut ctx, "simpleTrimMode"), "false", "first Escape leaves Trim mode");
    assert_eq!(eval(&mut ctx, "currentClip !== null"), "true", "first Escape keeps the clip open");
    ctx.eval(Source::from_bytes("key('Escape');")).unwrap();
    assert_eq!(eval(&mut ctx, "currentClip === null"), "true", "second Escape closes the clip");
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        currentClip = {};
        fields['clip-context-menu'].hidden = false;
        key('Escape');
        const clipMenuClosed = fields['clip-context-menu'].hidden && !!currentClip;
        fields['capture-region-menu'].hidden = false;
        key('Escape');
        const regionMenuClosed = fields['capture-region-menu'].hidden && !!currentClip;
        fields['first-run-setup'].hidden = false;
        key('Escape');
        return [clipMenuClosed, regionMenuClosed, !!currentClip];
      })()
    "#), "[true,true,true]");
}

#[test]
fn audio_track_rows_preserve_focus_and_refresh_selection_callbacks() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      class Node {
        constructor() { this.children = []; this.dataset = {}; }
        replaceChildren() { this.children = []; }
        append(...nodes) { this.children.push(...nodes); }
        appendChild(node) { this.append(node); }
        addEventListener(name, listener) { this['on' + name] = listener; }
        querySelectorAll() { return this.children.flatMap(row => row.children.filter(node => node.type === 'checkbox')); }
        focus() { document.activeElement = this; }
      }
      var document = {createElement: () => new Node()};
      var tracks = [{id:'output',kind:'output',label:'Game'}, {id:'microphone',kind:'microphone',label:'Mic'}];
      var clipAudioTracks = () => tracks;
      const rows = new Node();
      var called = '';
    "#)).unwrap();
    let app = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/app-core.js")).unwrap();
    let start = app.find("function audioTrackLabel(").unwrap();
    let end = app.find("function renderAudioTrackPanel(").unwrap();
    ctx.eval(Source::from_bytes(&app[start..end])).unwrap();
    ctx.eval(Source::from_bytes(r#"
      renderAudioTrackRows(rows, {}, new Set(['output']), () => { called = 'old'; });
      const checkbox = rows.querySelectorAll()[0];
      checkbox.focus();
      renderAudioTrackRows(rows, {}, new Set(['microphone']), () => { called = 'new'; });
    "#)).unwrap();
    assert_eq!(eval(&mut ctx, "rows.querySelectorAll()[0] === checkbox && document.activeElement === checkbox"), "true");
    assert_eq!(eval_json(&mut ctx, "rows.querySelectorAll().map(input => input.checked)"), "[false,true]");
    ctx.eval(Source::from_bytes("checkbox.onchange();")).unwrap();
    assert_eq!(eval(&mut ctx, "called"), "new", "reused inputs must call the current render's callback");
    ctx.eval(Source::from_bytes("rows.replaceChildren(); renderAudioTrackRows(rows, {}, new Set(), () => {});")).unwrap();
    assert_eq!(eval(&mut ctx, "rows.querySelectorAll().length"), "2", "tracks return after an empty clip");
}

#[test]
fn bookmark_markers_drop_unusable_offsets_and_duplicates() {
    let mut ctx = player_core_context();

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.bookmarkMarkers([{ t_s: 3 }, { t_s: 'x' }, { t_s: -1 }, {}, null, { t_s: 3 }]).map(m => m.t_s)"
        ),
        "[3]"
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.bookmarkMarkers(undefined)"),
        "[]"
    );
}

#[test]
fn markers_without_a_real_numeric_time_never_become_phantoms_at_zero() {
    let mut ctx = player_core_context();
    // `Number(null)` and `Number("")` are 0: those markers must be dropped, not planted at 0 s.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.bookmarkMarkers([{ t_s: null }, { t_s: '' }, { t_s: '4' }, { t_s: 2 }]).map(m => m.t_s)"
        ),
        "[2]"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.pluginReviewMarkers({ markers: [{ id: 'a', t_s: null }, { id: 'b', t_s: '' }, { id: 'c', t_s: '7' }, { id: 'd', t_s: 5 }] }).map(m => m.id + '@' + m.t_s)"
        ),
        r#"["d@5"]"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.clusterTimelineMarkers([{ t_s: null }, { t_s: '' }, { t_s: 10 }], { view: { start: 0, span: 60 }, widthPx: 600 }).map(c => c.t_s)"
        ),
        "[10]"
    );
    // A null-timed marker next to the playhead is not an anchor for a new trim.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.trimEntryRange({ duration: 120, playhead: 1, markers: [{ t_s: null }, { t_s: '' }] }).source"
        ),
        r#""playhead""#
    );
}

#[test]
fn review_marker_filters_honor_profile_declared_categories() {
    // A future supported game (CS2-shaped) whose kind names player-core has no
    // built-in knowledge of: its profile's marker_kinds categories alone must
    // opt events into the review surfaces.
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const CS_PRESENTATION = {
          marker_kinds: {
            PlayerKill: { category: 'kill' },
            PlayerDeath: { category: 'death' },
            BombPlanted: { category: 'objective' },
            RoundStart: { category: 'info' }
          }
        };
        const CS_SUMMARY = {
          player_name: 'Dain',
          team: 'CT',
          participants: [
            { player_name: 'Dain', team: 'CT' },
            { player_name: 'Rival', team: 'T' }
          ]
        };
        const CS_MARKERS = [
          { id: 'kill', kind: 'PlayerKill', actor: 'Dain', victim: 'Rival', involves_local_player: true },
          { id: 'death', kind: 'PlayerDeath', actor: 'Rival', victim: 'Dain', involves_local_player: true },
          { id: 'plant', kind: 'BombPlanted', actor: 'Rival', involves_local_player: false },
          { id: 'round', kind: 'RoundStart', actor: '', involves_local_player: false }
        ];
        "#,
    ))
    .expect("define profile-driven filter inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.reviewTimelineMarkers(CS_MARKERS, CS_SUMMARY, null, CS_PRESENTATION).map(m => m.id)"
        ),
        r#"["kill","death","plant"]"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.reviewMatchEventMarkers(CS_MARKERS, CS_SUMMARY, null, CS_PRESENTATION).map(m => m.id)"
        ),
        r#"["kill","death","plant"]"#
    );
    // Without the profile the kinds are unknown -> info category -> filtered out.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.reviewTimelineMarkers(CS_MARKERS, CS_SUMMARY, null, null)"
        ),
        "[]"
    );
}

#[test]
fn marker_count_pluralizes() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, "PlayerCore.markerSummary([])"), "no markers");
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerSummary([{ t_s: 1 }])"),
        "1 marker"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.markerSummary([{ t_s: 1 }, { t_s: 2 }])"
        ),
        "2 markers"
    );
}

#[test]
fn osu_play_blocks_format_intervals_and_details() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const OSU_PLAYS = [
          {
            external_id: 'score-2',
            artist: 'Camellia',
            title: "Exit This Earth's Atomosphere",
            difficulty: 'Extra',
            cover_url: 'https://assets.ppy.sh/beatmaps/1/covers/list.jpg',
            star_rating: 6.54,
            mods: ['HD', 'DT'],
            rank: 'A',
            passed: false,
            accuracy: 0.9876,
            derived_start: true,
            t_start_s: 10,
            t_end_s: 50
          },
          {
            external_id: 'score-3',
            artist: 'xi',
            title: 'Blue Zenith',
            difficulty: 'FOUR DIMENSIONS',
            cover_url: 'https://assets.ppy.sh/beatmaps/2/covers/list.jpg',
            star_rating: 5.43,
            mods: ['CL'],
            rank: 'S',
            passed: true,
            accuracy: 0.9912,
            pp: 321.4,
            derived_start: false,
            t_start_s: 60,
            t_end_s: 120
          }
        ];
        "#,
    ))
    .expect("define osu plays");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.playBlocks(OSU_PLAYS, 200).map(p => ({ id: p.externalId, left: p.leftPct, width: p.widthPct, title: p.title, details: p.details, estimated: p.estimated, incomplete: p.incomplete }))"
        ),
        r#"[{"id":"score-2","left":5,"width":20,"title":"Camellia - Exit This Earth's Atomosphere [Extra]","details":"Incomplete · A · 98.76% · +HDDT","estimated":true,"incomplete":true},{"id":"score-3","left":30,"width":30,"title":"xi - Blue Zenith [FOUR DIMENSIONS]","details":"Passed · S · 99.12% · 321pp","estimated":false,"incomplete":false}]"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.playRailItem(OSU_PLAYS[0])"),
        r#"{"title":"Camellia - Exit This Earth's Atomosphere [Extra]","artistTitle":"Camellia - Exit This Earth's Atomosphere","difficulty":"Extra","mods":"+HDDT","starRating":"6.54★","coverUrl":"https://assets.ppy.sh/beatmaps/1/covers/list.jpg","rank":"A","pp":"","accuracy":"98.76%","meta":"A ▸ Incomplete ▸ 98.76%","time":"0:10.0-0:50.0"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.playRailItem(OSU_PLAYS[1])"),
        r#"{"title":"xi - Blue Zenith [FOUR DIMENSIONS]","artistTitle":"xi - Blue Zenith","difficulty":"FOUR DIMENSIONS","mods":"","starRating":"5.43★","coverUrl":"https://assets.ppy.sh/beatmaps/2/covers/list.jpg","rank":"S","pp":"321pp","accuracy":"99.12%","meta":"S ▸ 321pp ▸ 99.12%","time":"1:00.0-2:00.0"}"#
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.playRailItem({ artist: 'ZUN', title: 'Necro-Fantasia', difficulty: 'Hard', beatmapset_id: 456, rank: 'B', accuracy: 0.95, t_start_s: 1 }).coverUrl"
        ),
        "https://assets.ppy.sh/beatmaps/456/covers/list.jpg"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.playRailItem({ artist: 'ZUN', title: 'Necro-Fantasia', difficulty: 'Hard', rank: 'B', accuracy: 0.95, t_start_s: 1, t_end_s: 30 }).meta"),
        "B ▸ Incomplete ▸ 95.00%"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.playRailItem({ artist: 'ZUN', title: 'Necro-Fantasia', difficulty: 'Hard', passed: true, rank: 'S', accuracy: 0.99, t_start_s: 1, t_end_s: 30 }).meta"),
        "S ▸ 99.00%"
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.playBlocks([{ passed: true, rank: 'S', accuracy: 0.99, t_start_s: 1, t_end_s: 30 }], 60).map(p => ({ details: p.details, incomplete: p.incomplete }))"),
        r#"[{"details":"Passed · S · 99.00%","incomplete":false}]"#
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.playRailItem({ artist: 'ZUN', title: 'Necro-Fantasia', difficulty: 'Hard', rank: 'F', accuracy: 0.95, t_start_s: 1, t_end_s: 30 }).meta"),
        "F ▸ 95.00%"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.playRailItem({ artist: 'ZUN', title: 'Necro-Fantasia', difficulty: 'Hard', t_start_s: 1, t_end_s: 30 }).meta"),
        "Incomplete"
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.playExportRange(OSU_PLAYS[0])"),
        r#"{"start":10,"end":50}"#
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.playExportRange({ t_start_s: 4 }) === null"
        ),
        "true"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.playSummary(OSU_PLAYS)"),
        "2 submitted plays"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.playResultSummary([{ passed: true, rank: 'S' }, { passed: false, rank: 'A' }, { passed: false, rank: 'B' }, { passed: false, rank: 'F' }])"
        ),
        "1 pass · 2 incomplete · 1 fail"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.playActiveIndex(OSU_PLAYS, 75)"),
        "1"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.playActiveIndex([{ t_start_s: 10, t_end_s: 70 }, { t_start_s: 45, t_end_s: 90 }], 50)"
        ),
        "1"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.playActiveIndex(OSU_PLAYS, 45, 1)"),
        "1"
    );
}

#[test]
fn osu_gallery_card_preview_summarizes_play_sidecar() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const OSU_CARD_CLIP = {
          markers: {
            plays: [
              { external_id: 'score-1', passed: true, t_start_s: 3, t_end_s: 40 },
              { external_id: 'score-2', passed: false, rank: 'F', t_start_s: 50, t_end_s: 80 }
            ]
          }
        };
        const OSU_PRESENTATION = {
          gallery: {
            summary: 'osu_set_plays',
            card: { title: 'osu_session_summary' }
          }
        };
        "#,
    ))
    .expect("define osu gallery preview");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.galleryCardPreview(OSU_CARD_CLIP, 'session', 'Jun 30 · 8:20 PM', OSU_PRESENTATION)"
        ),
        r#"{"title":"2 submitted plays","titleSource":"summary","summary":"1 pass · 1 fail"}"#
    );
}

#[test]
fn osu_gallery_card_preview_uses_clip_name_for_non_session_exports() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const OSU_EXPORT_PRESENTATION = {
          gallery: {
            summary: 'osu_set_plays',
            card: { title: 'osu_session_summary' }
          }
        };
        "#,
    ))
    .expect("define osu export gallery preview");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.galleryCardPreview({ name: 'I MY ME MINE - Trouble.mp4', markers: {} }, 'replay', 'Jul 1 · 1:20 AM', OSU_EXPORT_PRESENTATION)"
        ),
        r#"{"title":"I MY ME MINE - Trouble","titleSource":"clip","summary":""}"#
    );
}

#[test]
fn split_output_defaults_to_fallback_while_master_toggles_process_tracks() {
    let mut ctx = player_core_context();
    let model = eval_json(
        &mut ctx,
        r#"
        (() => {
          const tracks = [
            { id: 'output', kind: 'output', label: 'Output Audio' },
            { id: 'process:1', kind: 'process_output', label: 'Game' },
            { id: 'process:2', kind: 'process_output', label: 'Discord' },
            { id: 'microphone', kind: 'microphone', label: 'Microphone' },
          ];
          const defaults = PlayerCore.defaultAudioTrackIds(tracks);
          const normalizedDefaults = PlayerCore.selectedAudioTrackIds(tracks, defaults);
          const afterOff = PlayerCore.applyAudioTrackToggle(tracks, defaults, 'output', false);
          const afterOn = PlayerCore.applyAudioTrackToggle(tracks, afterOff, 'output', true);
          return {
            defaults,
            normalizedDefaults,
            outputDefault: PlayerCore.audioTrackRowState(tracks[0], tracks, defaults),
            afterOff,
            afterOn,
            outputOn: PlayerCore.audioTrackRowState(tracks[0], tracks, afterOn),
            outputPartial: PlayerCore.audioTrackRowState(tracks[0], tracks, ['process:1', 'microphone']),
            effectiveAfterOn: PlayerCore.selectedAudioTrackIds(tracks, afterOn),
          };
        })()
        "#,
    );

    assert_eq!(
        model,
        r#"{"defaults":["output","microphone"],"normalizedDefaults":["output","microphone"],"outputDefault":{"checked":true,"indeterminate":false},"afterOff":["microphone"],"afterOn":["process:1","process:2","microphone"],"outputOn":{"checked":true,"indeterminate":false},"outputPartial":{"checked":false,"indeterminate":true},"effectiveAfterOn":["process:1","process:2","microphone"]}"#
    );
}

#[test]
fn normal_output_track_remains_directly_selectable() {
    let mut ctx = player_core_context();
    let model = eval_json(
        &mut ctx,
        r#"
        (() => {
          const tracks = [
            { id: 'output', kind: 'output', label: 'Output Audio' },
            { id: 'microphone', kind: 'microphone', label: 'Microphone' },
          ];
          const defaults = PlayerCore.defaultAudioTrackIds(tracks);
          const afterOff = PlayerCore.applyAudioTrackToggle(tracks, defaults, 'output', false);
          return {
            defaults,
            afterOff,
            outputOff: PlayerCore.audioTrackRowState(tracks[0], tracks, afterOff),
            effectiveAfterOff: PlayerCore.selectedAudioTrackIds(tracks, afterOff),
          };
        })()
        "#,
    );

    assert_eq!(
        model,
        r#"{"defaults":["output","microphone"],"afterOff":["microphone"],"outputOff":{"checked":false,"indeterminate":false},"effectiveAfterOff":["microphone"]}"#
    );
}

#[test]
fn multi_track_default_selection_requires_preview() {
    let mut ctx = player_core_context();
    let model = eval_json(
        &mut ctx,
        r#"
        (() => {
          const splitTracks = [
            { id: 'output', kind: 'output', label: 'Output Audio' },
            { id: 'process:1', kind: 'process_output', label: 'Game' },
            { id: 'microphone', kind: 'microphone', label: 'Microphone' },
          ];
          const normalTracks = [
            { id: 'output', kind: 'output', label: 'Output Audio' },
            { id: 'microphone', kind: 'microphone', label: 'Microphone' },
          ];
          const singleTrack = [
            { id: 'output', kind: 'output', label: 'Output Audio' },
          ];
          return {
            splitDefault: PlayerCore.selectionNeedsPreview(splitTracks, PlayerCore.defaultAudioTrackIds(splitTracks)),
            normalDefault: PlayerCore.selectionNeedsPreview(normalTracks, PlayerCore.defaultAudioTrackIds(normalTracks)),
            normalPartial: PlayerCore.selectionNeedsPreview(normalTracks, ['microphone']),
            singleDefault: PlayerCore.selectionNeedsPreview(singleTrack, PlayerCore.defaultAudioTrackIds(singleTrack)),
          };
        })()
        "#,
    );

    assert_eq!(
        model,
        r#"{"splitDefault":true,"normalDefault":true,"normalPartial":true,"singleDefault":false}"#
    );
}

#[test]
fn review_audio_defaults_to_direct_fallback_and_explicit_tracks_need_preview() {
    let mut ctx = player_core_context();
    let model = eval_json(
        &mut ctx,
        r#"
        (() => {
          const tracks = [
            { id: 'output', kind: 'output', label: 'Output Audio' },
            { id: 'process:1', kind: 'process_output', label: 'Game' },
            { id: 'microphone', kind: 'microphone', label: 'Microphone' },
          ];
          const fallback = PlayerCore.directPlaybackAudioTrackIds(tracks);
          const process = PlayerCore.applyReviewAudioTrackToggle(
            tracks, fallback, 'process:1', true,
          );
          const withMic = PlayerCore.applyReviewAudioTrackToggle(
            tracks, process, 'microphone', true,
          );
          const restored = PlayerCore.applyReviewAudioTrackToggle(
            tracks, withMic, 'output', true,
          );
          const muted = PlayerCore.applyReviewAudioTrackToggle(
            tracks, fallback, 'output', false,
          );
          return {
            fallback,
            fallbackRow: PlayerCore.reviewAudioTrackRowState(tracks[0], tracks, fallback),
            fallbackNeedsPreview: PlayerCore.reviewSelectionNeedsPreview(tracks, fallback),
            process,
            withMic,
            restored,
            muted,
            expandedNeedsPreview: PlayerCore.reviewSelectionNeedsPreview(tracks, withMic),
          };
        })()
        "#,
    );

    assert_eq!(
        model,
        r#"{"fallback":["output"],"fallbackRow":{"checked":true,"indeterminate":false},"fallbackNeedsPreview":false,"process":["process:1"],"withMic":["process:1","microphone"],"restored":["output","microphone"],"muted":[],"expandedNeedsPreview":true}"#
    );
}

#[test]
fn review_direct_audio_fallback_uses_stream_zero_not_marker_order() {
    let mut ctx = player_core_context();
    let model = eval_json(
        &mut ctx,
        r#"
        (() => {
          const reordered = [
            { id: 'microphone', kind: 'microphone', track_index: 1 },
            { id: 'output', kind: 'output', track_index: 0 },
          ];
          const legacy = [
            { id: 'legacy-output', kind: 'output' },
            { id: 'legacy-microphone', kind: 'microphone' },
          ];
          return {
            reordered: PlayerCore.directPlaybackAudioTrackIds(reordered),
            reorderedMicNeedsPreview: PlayerCore.reviewSelectionNeedsPreview(
              reordered,
              ['microphone'],
            ),
            legacy: PlayerCore.directPlaybackAudioTrackIds(legacy),
          };
        })()
        "#,
    );

    assert_eq!(
        model,
        r#"{"reordered":["output"],"reorderedMicNeedsPreview":true,"legacy":["legacy-output"]}"#
    );
}

#[test]
fn key_intents_cover_the_documented_shortcuts() {
    let mut ctx = player_core_context();
    for code in ["Space", "KeyK"] {
        assert_eq!(
            eval_json(&mut ctx, &format!("PlayerCore.keyIntent('{code}', false)")),
            r#"{"kind":"toggle-play"}"#
        );
    }
    // Arrows jump 5s (Shift 1s); J/L step frames.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('ArrowLeft', false)"),
        r#"{"kind":"seek-by","seconds":-5}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('ArrowRight', false)"),
        r#"{"kind":"seek-by","seconds":5}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('ArrowLeft', true)"),
        r#"{"kind":"seek-by","seconds":-1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('ArrowRight', true)"),
        r#"{"kind":"seek-by","seconds":1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyJ', false)"),
        r#"{"kind":"step-frame","dir":-1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyL', false)"),
        r#"{"kind":"step-frame","dir":1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyJ', true)"),
        r#"{"kind":"step-frame","dir":-1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyL', true)"),
        r#"{"kind":"step-frame","dir":1}"#
    );
    // ,/. are a fixed 0.1s nudge regardless of Shift.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('Comma', false)"),
        r#"{"kind":"seek-by","seconds":-0.1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('Period', false)"),
        r#"{"kind":"seek-by","seconds":0.1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyI', false)"),
        r#"{"kind":"set-in"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyO', false)"),
        r#"{"kind":"set-out"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyM', false)"),
        r#"{"kind":"next-marker"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyM', true)"),
        r#"{"kind":"prev-marker"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('Escape', false)"),
        r#"{"kind":"close"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyZ', false)"),
        "null"
    );
    // Per-frame stepping lives on J/L.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyJ', false)"),
        r#"{"kind":"step-frame","dir":-1}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyL', false)"),
        r#"{"kind":"step-frame","dir":1}"#
    );
    // Zoom controls.
    for code in ["Equal", "NumpadAdd"] {
        assert_eq!(
            eval_json(&mut ctx, &format!("PlayerCore.keyIntent('{code}', false)")),
            r#"{"kind":"zoom","factor":0.5}"#
        );
    }
    for code in ["Minus", "NumpadSubtract"] {
        assert_eq!(
            eval_json(&mut ctx, &format!("PlayerCore.keyIntent('{code}', false)")),
            r#"{"kind":"zoom","factor":2}"#
        );
    }
    // \ fits the trim selection (the editing default); Shift+\ fits the whole clip.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('Backslash', false)"),
        r#"{"kind":"zoom-selection"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('Backslash', true)"),
        r#"{"kind":"zoom-fit"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyZ', true)"),
        r#"{"kind":"zoom-fit"}"#
    );
    // Jump controls.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('Home', false)"),
        r#"{"kind":"seek-to","seconds":0}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('End', false)"),
        r#"{"kind":"seek-to-end"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('ArrowUp', false)"),
        r#"{"kind":"prev-edit"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('ArrowDown', false)"),
        r#"{"kind":"next-edit"}"#
    );
    // S toggled snapping in the removed legacy timeline editor.
    assert_eq!(eval_json(&mut ctx, "PlayerCore.keyIntent('KeyS', false)"), "null");
}

#[test]
fn hotkey_recorder_formats_modifier_function_keys() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'F10', ctrlKey: false, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"F10"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'F9', ctrlKey: true, altKey: true, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Ctrl+Alt+F9"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ key: 'F13', ctrlKey: false, altKey: true, shiftKey: true })"
        ),
        r#"{"kind":"captured","value":"Alt+Shift+F13"}"#
    );
}

#[test]
fn hotkey_recorder_formats_modified_keyboard_keys() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'KeyG', ctrlKey: true, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Ctrl+G"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'ArrowLeft', ctrlKey: false, altKey: true, shiftKey: true })"
        ),
        r#"{"kind":"captured","value":"Alt+Shift+ArrowLeft"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'Digit1', ctrlKey: true, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Ctrl+1"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'Slash', ctrlKey: true, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Ctrl+Slash"}"#
    );
}

#[test]
fn hotkey_recorder_formats_mouse_buttons() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromMouseEvent({ button: 1, ctrlKey: true, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Ctrl+Middle"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromMouseEvent({ button: 3, ctrlKey: true, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Ctrl+Mouse4"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromMouseEvent({ button: 4, ctrlKey: false, altKey: true, shiftKey: true })"
        ),
        r#"{"kind":"captured","value":"Alt+Shift+Mouse5"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromMouseEvent({ button: 0, ctrlKey: false, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"invalid","message":"Use middle, Mouse4, or Mouse5 as a mouse shortcut."}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromMouseEvent({ button: 1, ctrlKey: false, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Middle"}"#
    );
}

#[test]
fn hotkey_recorder_reports_pending_cancel_and_invalid_inputs() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'ControlLeft', ctrlKey: true })"
        ),
        r#"{"kind":"pending","message":"Now press an F-key, mouse button, or keyboard key."}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'Escape' })"
        ),
        r#"{"kind":"cancel"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'F10', ctrlKey: false, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"F10"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'F12', ctrlKey: false, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"invalid","message":"F12 is reserved by Windows for debuggers."}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'KeyS', ctrlKey: true, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"captured","value":"Ctrl+S"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'KeyS', ctrlKey: false, altKey: false, shiftKey: false })"
        ),
        r#"{"kind":"invalid","message":"Use Ctrl, Alt, or Shift with this key."}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.hotkeyFromKeyEvent({ code: 'Tab', ctrlKey: false, altKey: true, shiftKey: false })"
        ),
        r#"{"kind":"invalid","message":"That shortcut is reserved by Windows."}"#
    );
}

#[test]
fn marker_styles_map_kinds_to_categories() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('ChampionKill')"),
        r#"{"glyph":"✕","cls":"kill"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('ChampionDeath')"),
        r#"{"glyph":"✕","cls":"death"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('ChampionAssist')"),
        r#"{"glyph":"+","cls":"assist"}"#
    );
    // FirstBlood is an annotation that rides along with its ChampionKill, so it
    // lives in the spree category — sharing "kill" would double-count it in
    // digests and render it twice on the filtered review surfaces.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('FirstBlood')"),
        r#"{"glyph":"★","cls":"spree"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('Multikill')"),
        r#"{"glyph":"★","cls":"spree"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('BaronKill')"),
        r#"{"glyph":"◆","cls":"objective"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('TurretKilled')"),
        r#"{"glyph":"▣","cls":"structure"}"#
    );
    // Unknown / future kinds degrade to the info dot, never crash.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('GameStart')"),
        r#"{"glyph":"•","cls":"info"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('SomethingNew')"),
        r#"{"glyph":"•","cls":"info"}"#
    );
}

#[test]
fn marker_styles_accept_injected_plugin_presentation() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"const P = {
          marker_kinds: {
            ChampionKill: { category: 'hero', glyph: '!' },
            DragonKill: { category: 'objective' }
          },
          marker_categories: {
            hero: { singular: 'hero play', plural: 'hero plays', glyph: '!' },
            objective: { singular: 'map objective', plural: 'map objectives', glyph: '◆' }
          }
        };"#,
    ))
    .expect("define presentation");

    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('ChampionKill', P)"),
        r#"{"glyph":"!","cls":"hero"}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.markerStyle('SomethingNew', P)"),
        r#"{"glyph":"•","cls":"info"}"#
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.markerDigest([{ kind: 'ChampionKill' }, { kind: 'ChampionKill' }, { kind: 'DragonKill' }, { kind: 'ChampionAssist' }], P)"
        ),
        "2 hero plays · 1 map objective · 1 assist"
    );
}

#[test]
fn marker_presentation_ignores_inherited_keys_and_rejects_unsafe_images() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const inheritedKinds = Object.create({
          constructor: { category: 'kill', icon: 'assets/markers/kill.png' },
          SneakyKind: { category: 'kill' }
        });
        inheritedKinds.RealKind = { category: 'objective' };
        const inheritedCategories = Object.create({
          constructor: { singular: 'forged', plural: 'forged', glyph: '!' }
        });
        inheritedCategories.objective = { singular: 'objective', plural: 'objectives', glyph: 'O' };
        const INHERITED_PRESENTATION = {
          marker_kinds: inheritedKinds,
          marker_categories: inheritedCategories
        };
        const OWN_DANGEROUS_PRESENTATION = JSON.parse(
          '{"marker_kinds":{"__proto__":{"category":"kill"},"constructor":{"category":"kill"}}}'
        );
        "#,
    ))
    .expect("define inherited presentation maps");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.markerStyle('SneakyKind', INHERITED_PRESENTATION)"
        ),
        r#"{"glyph":"•","cls":"info"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.markerStyle('RealKind', INHERITED_PRESENTATION)"
        ),
        r#"{"glyph":"O","cls":"objective"}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.markerKindConfig('constructor', INHERITED_PRESENTATION)"
        ),
        "{}"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "[PlayerCore.markerKindConfig('__proto__', OWN_DANGEROUS_PRESENTATION), PlayerCore.markerKindConfig('constructor', OWN_DANGEROUS_PRESENTATION)]"
        ),
        "[{},{}]"
    );

    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.safeMarkerImage('assets/markers/kill.png')"
        ),
        "assets/markers/kill.png"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.safeMarkerImage('data:image/png;base64,a2lsbA==')"
        ),
        "data:image/png;base64,a2lsbA=="
    );
    for unsafe_image in [
        "assets/markers/../kill.png",
        "https://tracker.example/marker.png",
        "assets/markers/kill.png\");color:red/*",
        "data:image/svg+xml,<svg onload=alert(1)>",
    ] {
        let encoded = serde_json::to_string(unsafe_image).expect("JSON image fixture");
        assert_eq!(
            eval(&mut ctx, &format!("PlayerCore.safeMarkerImage({encoded})")),
            ""
        );
    }
}

#[test]
fn ruler_marks_pick_nice_steps() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.rulerMarks(22, 8).map(m => m.t)"),
        "[0,5,10,15,20]"
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.rulerMarks(22, 8).map(m => m.label)"),
        r#"["0:00","0:05","0:10","0:15","0:20"]"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.rulerMarks(1200, 8).map(m => m.t)"),
        "[0,300,600,900,1200]"
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.rulerMarks(6, 8).map(m => m.t)"),
        "[0,1,2,3,4,5,6]"
    );
    assert_eq!(eval_json(&mut ctx, "PlayerCore.rulerMarks(0, 8)"), "[]");
}

#[test]
fn ruler_marks_range_covers_a_zoomed_window() {
    let mut ctx = player_core_context();
    // A 20s window at 30s: 5s steps, only the marks that fall inside the window.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.rulerMarksRange(30, 20, 8).map(m => m.t)"
        ),
        "[30,35,40,45,50]"
    );
    // A start off the step grid rounds up to the first mark in view.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.rulerMarksRange(32, 20, 8).map(m => m.t)"
        ),
        "[35,40,45,50]"
    );
    // Starting at zero matches the whole-clip ruler.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.rulerMarksRange(0, 22, 8).map(m => m.t)"
        ),
        "[0,5,10,15,20]"
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.rulerMarksRange(0, 0, 8)"),
        "[]"
    );
}

#[test]
fn timeline_view_window_maps_positions_and_pointer() {
    let mut ctx = player_core_context();
    // percentForView locates a time within the visible window, unclamped so the
    // caller can clip content that lies outside 0–100%.
    assert_eq!(
        eval(&mut ctx, "PlayerCore.percentForView(15, 10, 20)"),
        "25"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.percentForView(5, 10, 20)"),
        "-25"
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.percentForView(5, 0, 0)"), "0");

    // timelineTimeView maps pointer x into the window, then clamps to the clip.
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.timelineTimeView(150, 100, 200, 10, 20, 60)"
        ),
        "15"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.timelineTimeView(50, 100, 200, 10, 20, 60)"
        ),
        "10"
    );

    // clampView pins the window inside [0, duration]; span 0 means whole clip.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.clampView(0, 0, 60)"),
        r#"{"start":0,"span":60}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.clampView(55, 20, 60)"),
        r#"{"start":40,"span":20}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.clampView(-5, 100, 60)"),
        r#"{"start":0,"span":60}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.clampView(0, 20, 0)"),
        r#"{"start":0,"span":0}"#
    );
}

#[test]
fn playhead_repaints_only_when_a_difference_would_show() {
    let mut ctx = player_core_context();
    let mut delay = |current: &str, rate: &str, span: &str, pixel_ratio: u32| {
        eval_json(&mut ctx, &format!(
            "Math.round(PlayerCore.playheadPaintDelayMs({{current:{current},rate:{rate},width:1000,span:{span},pixelRatio:{pixel_ratio}}}))"
        ))
    };
    // Short or zoomed-in views move fast: every 60 Hz frame, but no more.
    assert_eq!(delay("1", "1", "9", 1), "12");
    // A quarter pixel of a two-minute clip takes 30 ms, half that at 2x or 2x DPI.
    assert_eq!(delay("1", "1", "120", 1), "30");
    assert_eq!(delay("1", "2", "120", 1), "15");
    assert_eq!(delay("1", "1", "120", 2), "15");
    // The readout rounds, so it changes at x.x5 however slowly the playhead moves.
    assert_eq!(delay("1", "1", "3600", 1), "50");
    assert_eq!(delay("1.03", "1", "3600", 1), "20");
    assert_eq!(delay("1", "2", "3600", 1), "25");
}

#[test]
fn quick_trim_range_centers_on_playhead_and_clamps_to_clip() {
    let mut ctx = player_core_context();

    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.quickTrimRange(50, 120)"),
        r#"{"start":35,"end":65}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.quickTrimRange(4, 120)"),
        r#"{"start":0,"end":30}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.quickTrimRange(118, 120)"),
        r#"{"start":90,"end":120}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.quickTrimRange(8, 12)"),
        r#"{"start":0,"end":12}"#
    );
}

#[test]
fn trim_playback_stops_at_the_out_point_without_constraining_scrubbing() {
    let mut ctx = player_core_context();

    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.trimPlaybackStopTime(true, false, 8, 8)"
        ),
        "8"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.trimPlaybackStopTime(true, false, 8.2, 8)"
        ),
        "8"
    );
    for expression in [
        "PlayerCore.trimPlaybackStopTime(true, false, 7.9, 8)",
        "PlayerCore.trimPlaybackStopTime(false, false, 8.2, 8)",
        "PlayerCore.trimPlaybackStopTime(true, true, 8.2, 8)",
        "PlayerCore.trimPlaybackStopTime(true, false, NaN, 8)",
    ] {
        assert_eq!(eval(&mut ctx, expression), "null");
    }
}

#[test]
fn zoom_view_keeps_the_anchor_time_fixed() {
    let mut ctx = player_core_context();
    // Zoom in to half span, anchored mid-window: the center time stays put.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.zoomView(0, 60, 60, 0.5, 0.5, 1)"),
        r#"{"start":15,"span":30}"#
    );
    // Anchored at the left edge keeps the left time pinned.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.zoomView(0, 60, 60, 0, 0.5, 1)"),
        r#"{"start":0,"span":30}"#
    );
    // Zooming back out never exceeds the clip and re-pins to the start.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.zoomView(15, 30, 60, 0.5, 4, 1)"),
        r#"{"start":0,"span":60}"#
    );
    // The span floor caps how far in you can zoom.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.zoomView(0, 60, 60, 0, 0.001, 1)"),
        r#"{"start":0,"span":1}"#
    );
    // Zero duration is a no-op window.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.zoomView(0, 0, 0, 0.5, 0.5, 1)"),
        r#"{"start":0,"span":0}"#
    );
}

#[test]
fn pan_view_slides_and_clamps_the_window() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.panView(10, 20, 100, 5)"),
        r#"{"start":15,"span":20}"#
    );
    // Panning past either end stops at the edge.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.panView(10, 20, 100, -50)"),
        r#"{"start":0,"span":20}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.panView(90, 20, 100, 50)"),
        r#"{"start":80,"span":20}"#
    );
    // Zoomed out (span 0) is a no-op: the whole clip stays in view.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.panView(0, 0, 100, 30)"),
        r#"{"start":0,"span":100}"#
    );
}

#[test]
fn view_for_range_frames_the_selection() {
    let mut ctx = player_core_context();
    // A mid-clip range gets symmetric padding.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.viewForRange(20, 40, 100, 0.05, 1)"),
        r#"{"start":19,"span":22}"#
    );
    // A zero-width selection floors to the min span, recentered on the point.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.viewForRange(50, 50, 100, 0.05, 1)"),
        r#"{"start":49.5,"span":1}"#
    );
    // The padded span never exceeds the clip.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.viewForRange(0, 100, 100, 0.05, 1)"),
        r#"{"start":0,"span":100}"#
    );
    // Zero duration is a no-op window.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.viewForRange(0, 10, 0, 0.05, 1)"),
        r#"{"start":0,"span":0}"#
    );
}

#[test]
fn trim_edge_pan_preserves_zoom_and_scales_with_elapsed_time() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      const pan = (x, start=40, span=20, dt=0.05) => PlayerCore.edgePanView(x, 100, 200, start, span, 120, dt);
    "#)).unwrap();
    assert_eq!(eval_json(&mut ctx, "pan(100)"), r#"{"start":39.5,"span":20}"#);
    assert_eq!(eval_json(&mut ctx, "pan(300)"), r#"{"start":40.5,"span":20}"#);
    assert_eq!(eval_json(&mut ctx, "pan(200)"), r#"{"start":40,"span":20}"#);
    assert_eq!(eval(&mut ctx, "pan(120).start > pan(100).start && pan(120).start < 40"), "true", "scroll slower near the inner edge of the hot zone");
    assert_eq!(eval_json(&mut ctx, "pan(-100)"), eval_json(&mut ctx, "pan(100)"), "outside pointers do not accelerate without limit");
    assert_eq!(eval_json(&mut ctx, "pan(100, 0.2)"), r#"{"start":0,"span":20}"#);
    assert_eq!(eval_json(&mut ctx, "pan(300, 99.8)"), r#"{"start":100,"span":20}"#);
    assert_eq!(eval_json(&mut ctx, "pan(300, 0, 0)"), r#"{"start":0,"span":120}"#);
    assert_eq!(eval_json(&mut ctx, "pan(300, 40, 20, 5)"), eval_json(&mut ctx, "pan(300)"), "a stalled animation frame must not jump the selection");
    for expression in ["pan(NaN)", "pan(300, 40, 20, 0)", "pan(300, 40, 20, -1)", "pan(300, 40, 20, Infinity)", "PlayerCore.edgePanView(300,100,0,40,20,120,0.05)"] {
        assert_eq!(eval_json(&mut ctx, expression), r#"{"start":40,"span":20}"#);
    }
    assert_eq!(eval(&mut ctx, r#"(()=>{
      const run = (count, dt) => { let start=40; for(let i=0;i<count;i++) start=pan(300,start,20,dt).start; return start; };
      return Math.abs(run(10,0.01)-run(2,0.05)) < 1e-8;
    })()"#), "true", "scrolling speed is independent of refresh rate");
}

fn timeline_drag_context() -> Context {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var {clampView,panView,zoomView,timelineTimeView,snapTime,snapCandidates,trimDrag,resolveTrim,slideTrim,trimSummary,SNAP_THRESHOLD_PX,MIN_VIEW_SPAN_S} = PlayerCore;
      var currentClip = {duration_s:120}, simpleTrimMode=true, dragging=null, zoomStart=40, zoomSpan=20, trimStart=40, trimEnd=60;
      var clock=0, frameId=0, frames=new Map(), markers=[];
      var performance={now:()=>clock};
      var requestAnimationFrame=cb=>{frames.set(++frameId,cb);return frameId;};
      var cancelAnimationFrame=id=>frames.delete(id);
      var advance=ms=>{clock+=ms;const batch=[...frames.values()];frames.clear();for(const cb of batch) cb(clock);};
      class Node {
        constructor(){
          this.listeners={};
          this.classList=new Set();
          this.classList.remove=this.classList.delete;
          this.classList.contains=this.classList.has;
          this.style={};this.capture=null;
        }
        getBoundingClientRect(){rectReads++;return {left:100,width:200};}
        addEventListener(name,cb){this.listeners[name]=cb;}
        setPointerCapture(id){this.capture=id;}
        hasPointerCapture(id){return this.capture===id;}
        releasePointerCapture(){this.capture=null;}
      }
      var fields=Object.fromEntries(['timeline','playhead','handle-in','handle-out','trim-band','trim-summary'].map(id=>[id,new Node()]));
      var rectReads=0, viewBuilds=0;
      var $=id=>fields[id];
      var document={hidden:false,dialogOpen:false,listeners:{},querySelector(){return this.dialogOpen ? {} : null;},addEventListener(name,cb){this.listeners[name]=cb;}};
      var window={listeners:{},addEventListener(name,cb){this.listeners[name]=cb;}};
      var video={currentTime:60,paused:true,plays:0,addEventListener(){},pause(){this.paused=true;},play(){this.plays++;this.paused=false;return {catch(){}};}};
      var clipDuration=()=>currentClip ? currentClip.duration_s : 0;
      var reviewPlayheadTime=()=>video.currentTime;
      var timelineMarkers=()=>markers;
      var seekTo=t=>{video.currentTime=t;};
      var railScrolls=[];
      var syncGameEventRail=(time, {force})=>railScrolls.push(['event',time,force,dragging]);
      var syncGamePlayRail=(time, {force})=>railScrolls.push(['play',time,force,dragging]);
      var activeGroup=()=>null;
      var pointer=x=>({clientX:x,pointerId:1,altKey:true});
    "#)).unwrap();
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let timeline = fs::read_to_string(ui.join("review-timeline.js")).unwrap();
    ctx.eval(Source::from_bytes(&timeline)).unwrap();
    ctx.eval(Source::from_bytes(r#"
      renderRuler=()=>{viewBuilds++;};renderPlayBlocks=()=>{};renderMarkers=()=>{};paintTimeline=()=>{};
      timelineMarkerData=()=>({timelineMarkers:timelineMarkers()});
      applyTimelineEditorPreference=()=>{};
      seekTo=t=>{video.currentTime=t;};
      var setup=(kind,x,alt=true,eventMarkers=[])=>{
        endDrag({resume:false});currentClip={duration_s:120};simpleTrimMode=true;settingsOpen=false;document.hidden=false;document.dialogOpen=false;
        zoomStart=40;zoomSpan=20;trimStart=kind==='in'?45:40;trimEnd=kind==='out'?55:60;
        video.currentTime=kind==='in'?trimStart:trimEnd;video.paused=true;markers=eventMarkers;
        const grabX=kind==='in'?150:kind==='out'?250:200;
        startDrag(kind,{...pointer(grabX),altKey:alt});
        moveDrag({...pointer(x),altKey:alt});
      };
    "#)).unwrap();
    let main = fs::read_to_string(ui.join("main.js")).unwrap();
    let start = main.find("$(\"timeline\").addEventListener(\"pointerup\"").unwrap();
    let end = main[start..].find("document.addEventListener(\"keydown\", (ev) => {").unwrap() + start;
    ctx.eval(Source::from_bytes(&main[start..end])).unwrap();
    ctx
}

#[test]
fn playhead_waits_between_paints_without_leaking_work_across_pause_or_combo_playback() {
    let mut ctx = timeline_drag_context();
    ctx.eval(Source::from_bytes(r#"
        var {fmtTenths, percentForView} = PlayerCore;
        var devicePixelRatio = 1, timers = new Map();
        var setTimeout = cb => { timers.set(++frameId, cb); return frameId; };
        var clearTimeout = id => timers.delete(id);
        var flushTimers = () => {
            const pending = [...timers.values()];
            timers.clear();
            for (const cb of pending) cb();
        };
        fields['time-readout'] = new Node();
        fields['combo-toggle'] = {hidden: true};
        fields['show-combo'] = {checked: true};
        zoomSpan = 0;
        video.playbackRate = 1;
        video.paused = false;
        startPlayheadLoop();
        advance(16);
        startPlayheadLoop();
    "#)).unwrap();
    let state = "[fields['time-readout'].textContent, timers.size, frames.size]";
    assert_eq!(eval_json(&mut ctx, state), r#"["1:00.0 / 2:00.0",1,0]"#);
    eval(&mut ctx, "video.currentTime = 61; flushTimers(); advance(50);");
    assert_eq!(eval_json(&mut ctx, state), r#"["1:01.0 / 2:00.0",1,0]"#);
    eval(&mut ctx, "video.paused = true; stopPlayheadLoop(); flushTimers();");
    assert_eq!(eval_json(&mut ctx, state), r#"["1:01.0 / 2:00.0",0,0]"#);
    eval(&mut ctx, "fields['combo-toggle'].hidden = false; video.paused = false; startPlayheadLoop(); advance(16);");
    assert_eq!(eval_json(&mut ctx, state), r#"["1:01.0 / 2:00.0",0,1]"#);
    eval(&mut ctx, "stopPlayheadLoop();");
    assert_eq!(eval_json(&mut ctx, state), r#"["1:01.0 / 2:00.0",0,0]"#);
}

#[test]
fn trim_edge_drag_scrolls_while_held_and_stops_on_release_or_teardown() {
    let mut ctx = timeline_drag_context();
    ctx.eval(Source::from_bytes("setup('out',300);advance(0);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimEnd,frames.size]"), "[40,60,1]", "a callback in the pointer move's clock tick must keep the drag alive");
    ctx.eval(Source::from_bytes("advance(50);advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,zoomSpan,trimStart,trimEnd,video.currentTime]"), "[41,20,40,61,61]", "stationary edge hold keeps extending the out point");
    ctx.eval(Source::from_bytes("setup('in',100);advance(50);advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimStart,trimEnd]"), "[39,39,60]");
    ctx.eval(Source::from_bytes("moveDrag(pointer(200));const stoppedStart=zoomStart;advance(50);")).unwrap();
    assert_eq!(eval(&mut ctx, "zoomStart===stoppedStart && frames.size===0"), "true", "moving away from the edge stops scrolling");
    ctx.eval(Source::from_bytes("moveDrag(pointer(100));advance(50);")).unwrap();
    assert_eq!(eval(&mut ctx, "zoomStart<stoppedStart"), "true", "returning to the edge restarts scrolling");
    ctx.eval(Source::from_bytes("setup('out',300,false,[{t_s:61,kind:'Bookmark'}]);advance(50);")).unwrap();
    assert_eq!(eval(&mut ctx, "trimEnd"), "61", "existing snapping follows the shifted view");
    ctx.eval(Source::from_bytes("advance(50);advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimEnd,frames.size]"), "[41.5,61,1]", "a stationary drag keeps scrolling while snapped");
    ctx.eval(Source::from_bytes("advance(50);")).unwrap();
    assert_eq!(eval(&mut ctx, "trimEnd>61 && frames.size===1"), "true", "a stationary drag continues past the snap tolerance");
    ctx.eval(Source::from_bytes("setup('out',300,false,[{t_s:61,kind:'Bookmark'}]);advance(50);document.listeners.keydown({altKey:true});advance(25);")).unwrap();
    assert_eq!(eval(&mut ctx, "trimEnd"), "60.75", "Alt bypasses snapping without pointer motion");
    ctx.eval(Source::from_bytes("document.listeners.keyup({altKey:false});advance(25);")).unwrap();
    assert_eq!(eval(&mut ctx, "trimEnd===61 && frames.size===1"), "true", "releasing Alt restores snapping without stopping the pan");
    ctx.eval(Source::from_bytes("setup('out',300,true,[{t_s:61,kind:'Bookmark'}]);advance(50);")).unwrap();
    assert_eq!(eval(&mut ctx, "trimEnd"), "60.5", "Alt still bypasses snapping");
    ctx.eval(Source::from_bytes("setup('out',200,false,[{t_s:50.5,kind:'Bookmark'}]);advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[trimEnd,frames.size]"), "[50.5,0]");
    ctx.eval(Source::from_bytes("document.listeners.keydown({altKey:true});")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[trimEnd,frames.size]"), "[50,0]", "Alt updates snapping immediately after edge scrolling stops");
    ctx.eval(Source::from_bytes("document.listeners.keyup({altKey:false});")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[trimEnd,frames.size]"), "[50.5,0]");
    ctx.eval(Source::from_bytes("document.dialogOpen=true;document.listeners.keydown({altKey:true});")).unwrap();
    assert_eq!(eval(&mut ctx, "dragging===null && trimEnd===50.5 && frames.size===0"), "true", "a dialog cancels stationary modifier updates behind it");
    for (kind, x) in [("in", 300), ("out", 100)] {
        ctx.eval(Source::from_bytes(&format!("setup('{kind}',{x});advance(50);"))).unwrap();
        assert_eq!(eval(&mut ctx, "zoomStart===40 && frames.size===0 && (trimEnd-trimStart).toFixed(1)==='0.1'"), "true", "do not scroll past the other handle");
    }
    ctx.eval(Source::from_bytes("setup('out',300);zoomStart=99.8;trimStart=99.8;trimEnd=119.8;moveDrag(pointer(300));advance(50);advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimEnd,frames.size]"), "[100,120,0]");
    ctx.eval(Source::from_bytes("setup('in',100);zoomStart=0.2;trimStart=0.2;moveDrag(pointer(100));advance(50);advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimStart,frames.size]"), "[0,0,0]");
    for event in ["pointerup", "pointercancel", "lostpointercapture"] {
        ctx.eval(Source::from_bytes(&format!("setup('out',300);advance(50);fields.timeline.listeners.{event}();const before{event}=trimEnd;advance(50);"))).unwrap();
        assert_eq!(eval(&mut ctx, &format!("dragging===null && frames.size===0 && trimEnd===before{event} && fields.timeline.capture===null")), "true");
    }
    for action in ["resetZoom();", "setSimpleTrimMode(false);", "window.listeners.blur();", "settingsOpen=true;advance(50);", "document.dialogOpen=true;advance(50);", "document.hidden=true;advance(50);", "currentClip=null;advance(50);"] {
        ctx.eval(Source::from_bytes(&format!("setup('out',300);{action}"))).unwrap();
        assert_eq!(eval(&mut ctx, "dragging===null && frames.size===0"), "true", "cancel obsolete drag work: {action}");
    }
    for kind in ["scrub", "slide"] {
        ctx.eval(Source::from_bytes(&format!("setup('{kind}',300);advance(50);"))).unwrap();
        assert_eq!(eval(&mut ctx, "zoomStart===40 && frames.size===0"), "true", "edge pan is limited to handles");
    }
    ctx.eval(Source::from_bytes("setup('out',300);zoomStart=0;zoomSpan=0;moveDrag(pointer(300));advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,zoomSpan,trimEnd,frames.size]"), "[0,0,120,0]");
    ctx.eval(Source::from_bytes("setup('out',300);endDrag({resume:false});zoomStart=40;zoomSpan=20;trimStart=40;trimEnd=60;startDrag('out',pointer(300));advance(50);advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimEnd,frames.size]"), "[40,60,0]", "pressing an edge-adjacent handle does not start scrolling");
    ctx.eval(Source::from_bytes("moveDrag(pointer(302));advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimEnd,frames.size]"), "[40,60,0]", "small pointer jitter does not arm scrolling");
    ctx.eval(Source::from_bytes("moveDrag(pointer(305));advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,trimEnd,frames.size]"), "[40.5,60.5,1]");
    ctx.eval(Source::from_bytes("setup('out',300);moveDrag({...pointer(100),pointerId:2});endDrag({pointerId:2});advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[dragging,zoomStart,trimEnd]"), r#"["out",40.5,60.5]"#, "another pointer cannot redirect or release the active drag");
    ctx.eval(Source::from_bytes("endDrag({resume:false});video.paused=false;startDrag('out',pointer(300));window.listeners.blur();")).unwrap();
    assert_eq!(eval(&mut ctx, "video.paused && video.plays===0 && !resumeAfterDrag"), "true", "focus loss must not resume playback");
    ctx.eval(Source::from_bytes("video.paused=false;startDrag('out',pointer(300));fields.timeline.listeners.pointerup();")).unwrap();
    assert_eq!(eval(&mut ctx, "video.plays===1 && !resumeAfterDrag"), "true", "normal release preserves playback resumption");
    ctx.eval(Source::from_bytes("setup('out',300);rectReads=0;viewBuilds=0;moveDrag(pointer(280));moveDrag(pointer(300));advance(50);")).unwrap();
    assert_eq!(eval_json(&mut ctx, "[rectReads,viewBuilds,frames.size]"), "[0,1,1]", "pointer updates and edge pan share the cached rectangle and frame");
    ctx.eval(Source::from_bytes(r#"
      var wheel = (dx, dy) => onTimelineWheel({deltaX:dx,deltaY:dy,clientX:200,preventDefault(){}});
      wheel(0, -100); advance(50);
      var dragSpan = zoomSpan;
      endDrag({resume:false});
      var beforeWheel = zoomSpan;
      viewBuilds=0; rectReads=0;
      wheel(0, -100); wheel(0, -100);
      fields.timeline.listeners.lostpointercapture({type:'lostpointercapture',pointerId:1});
    "#)).unwrap();
    assert_eq!(eval_json(&mut ctx, "[dragSpan,zoomSpan,frames.size,viewBuilds,rectReads]"), "[20,20,1,0,0]", "wheel uses cached geometry and survives a stale release");
    ctx.eval(Source::from_bytes("advance(50);")).unwrap();
    assert_eq!(eval(&mut ctx, "Math.abs(zoomSpan - beforeWheel * Math.exp(-0.3)) < 1e-8 && viewBuilds===1 && frames.size===0"), "true");
    ctx.eval(Source::from_bytes("startDrag('scrub',pointer(150));moveDrag(pointer(180));moveDrag(pointer(190));fields.timeline.listeners.pointerup(pointer(195));")).unwrap();
    assert_eq!(eval(&mut ctx, "Math.abs(video.currentTime - (zoomStart + zoomSpan * .475)) < 1e-8 && frames.size===0"), "true", "release flushes the final pointer position even before the scheduled frame");
    ctx.eval(Source::from_bytes("fields.timeline.setPointerCapture=()=>{throw Error('lost pointer');};startDrag('out',pointer(300));")).unwrap();
    assert_eq!(eval(&mut ctx, "dragging===null && frames.size===0"), "true");
}

#[test]
fn same_frame_wheel_events_multiply_their_individually_limited_zoom() {
    let mut ctx = timeline_drag_context();
    ctx.eval(Source::from_bytes(r#"
        fields.timeline.getBoundingClientRect = () => ({left: 100, width: 600});
        var pageWheel = deltaY => onTimelineWheel({
          deltaX: 0, deltaY, deltaMode: 2, clientX: 400, preventDefault() {}
        });
        pageWheel(-1);
        pageWheel(-1);
    "#)).unwrap();
    assert_eq!(eval_json(&mut ctx, "[zoomStart,zoomSpan,frames.size,viewBuilds]"), "[40,20,1,0]");
    ctx.eval(Source::from_bytes("advance(16);")).unwrap();
    assert_eq!(
        eval_json(&mut ctx, "[zoomStart,zoomSpan,frames.size,viewBuilds]"),
        "[47.5,5,0,1]",
        "two 0.5 zoom factors combine to 0.25 in one view update",
    );
    ctx.eval(Source::from_bytes("pageWheel(1); pageWheel(1); advance(16);")).unwrap();
    assert_eq!(
        eval_json(&mut ctx, "[zoomStart,zoomSpan,frames.size,viewBuilds]"),
        "[40,20,0,2]",
        "two 2.0 zoom factors combine to 4.0 in one view update",
    );
    ctx.eval(Source::from_bytes(r##"
        var menuWheelPrevented = false;
        onTimelineWheel({
          deltaX: 0, deltaY: -1, deltaMode: 2, clientX: 400,
          target: { closest: (selector) => selector === "#marker-cluster-menu" ? {} : null },
          preventDefault() { menuWheelPrevented = true; },
        });
        advance(16);
    "##)).unwrap();
    assert_eq!(
        eval_json(&mut ctx, "[zoomStart,zoomSpan,frames.size,menuWheelPrevented]"),
        "[40,20,0,false]",
        "the marker menu scrolls its own list instead of zooming the timeline",
    );
}

#[test]
fn slide_snap_highlights_both_handles_and_clears_when_unsnapped_or_released() {
    let mut ctx = timeline_drag_context();
    ctx.eval(Source::from_bytes(r#"
      trimStart=45; trimEnd=49; video.currentTime=40;
      markers=[{t_s:50,kind:'Bookmark'}];
      startDrag('slide',{...pointer(170),altKey:false});
      moveDrag({...pointer(178),altKey:false});
      advance(16);
      var snapped=()=>['handle-in','handle-out','trim-band'].map(id=>fields[id].classList.contains('snapped'));
    "#)).unwrap();
    assert_eq!(eval_json(&mut ctx, "[trimStart,trimEnd,snapped()]"), "[46,50,[true,true,false]]");
    ctx.eval(Source::from_bytes("document.listeners.keydown({altKey:true});")).unwrap();
    assert_eq!(eval_json(&mut ctx, "snapped()"), "[false,false,false]");
    ctx.eval(Source::from_bytes("document.listeners.keyup({altKey:false});")).unwrap();
    assert_eq!(eval_json(&mut ctx, "snapped()"), "[true,true,false]");
    ctx.eval(Source::from_bytes("fields.timeline.listeners.pointerup({pointerId:1,type:'pointerup'});")).unwrap();
    assert_eq!(eval_json(&mut ctx, "snapped()"), "[false,false,false]");
}

#[test]
fn scrub_release_resyncs_both_rails_at_the_final_position() {
    let mut ctx = timeline_drag_context();
    ctx.eval(Source::from_bytes(r#"
      startDrag('scrub',pointer(150));
      moveDrag(pointer(180));
      advance(16);
      moveDrag(pointer(200));
      var duringDrag = railScrolls.length;
      fields.timeline.listeners.pointerup({...pointer(220),type:'pointerup'});
      fields.timeline.listeners.lostpointercapture({pointerId:1,type:'lostpointercapture'});
      startDrag('scrub',pointer(150));
      endDrag({resume:false});
    "#)).unwrap();
    assert_eq!(
        eval_json(&mut ctx, "[duringDrag,railScrolls]"),
        r#"[0,[["event",52,true,null],["play",52,true,null]]]"#
    );
}

#[test]
fn follow_view_pages_and_centers() {
    let mut ctx = player_core_context();
    // Page: no change while the playhead is inside the window.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.followView(10, 20, 100, 15, 'page')"),
        r#"{"start":10,"span":20}"#
    );
    // Page: re-page when the playhead leaves the right / left edge.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.followView(10, 20, 100, 35, 'page')"),
        r#"{"start":33,"span":20}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.followView(50, 20, 100, 40, 'page')"),
        r#"{"start":38,"span":20}"#
    );
    // Smooth keeps the playhead centered.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.followView(0, 20, 100, 50, 'smooth')"),
        r#"{"start":40,"span":20}"#
    );
    // None leaves the window alone.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.followView(10, 20, 100, 99, 'none')"),
        r#"{"start":10,"span":20}"#
    );
    // Zoomed out never follows.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.followView(0, 0, 100, 50, 'page')"),
        r#"{"start":0,"span":100}"#
    );
}

#[test]
fn snap_time_snaps_within_a_pixel_tolerance() {
    let mut ctx = player_core_context();
    // 8px / 100 px-per-s = 0.08s tolerance; 0.05s away snaps.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.snapTime(10.05, [10, 20], 100, 8)"),
        r#"{"t":10,"snapped":true,"target":10}"#
    );
    // Beyond tolerance, the time passes through untouched.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.snapTime(10.2, [10, 20], 100, 8)"),
        r#"{"t":10.2,"snapped":false,"target":null}"#
    );
    // Picks the closer of two candidates.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.snapTime(10.6, [10, 11], 100, 80)"),
        r#"{"t":11,"snapped":true,"target":11}"#
    );
    // No candidates / non-positive scale never snap.
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.snapTime(5, [], 100, 8)"),
        r#"{"t":5,"snapped":false,"target":null}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.snapTime(5, [1, 2], 0, 8)"),
        r#"{"t":5,"snapped":false,"target":null}"#
    );
    // Tolerance scales with pixels-per-second (more zoom => tighter snap).
    assert_eq!(
        eval(&mut ctx, "PlayerCore.snapTime(10.1, [10], 50, 8).snapped"),
        "true"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.snapTime(10.1, [10], 200, 8).snapped"),
        "false"
    );
}

#[test]
fn snap_candidates_collect_and_exclude() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.snapCandidates(100, [{t_s:30}], 50, 10, 90)"
        ),
        "[0,10,30,50,90,100]"
    );
    // The moving element (here the in-edge and the playhead) is excluded.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.snapCandidates(100, [{t_s:30}], 50, 10, 90, ['in','playhead'])"
        ),
        "[0,30,90,100]"
    );
    // Duplicates collapse and the list stays sorted.
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.snapCandidates(100, [{t_s:0},{t_s:100}], 0, 0, 100)"
        ),
        "[0,100]"
    );
}

#[test]
fn frame_step_falls_back_when_fps_unknown() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "Math.round(PlayerCore.frameStep(60) * 1e6)"),
        "16667"
    );
    // 0 / NaN / negative fps all fall back to the 1/30 default.
    assert_eq!(
        eval(&mut ctx, "Math.round(PlayerCore.frameStep(0) * 1e6)"),
        "33333"
    );
    assert_eq!(
        eval(&mut ctx, "Math.round(PlayerCore.frameStep(NaN) * 1e6)"),
        "33333"
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.frameStep(-5, 0.5)"), "0.5");
}

#[test]
fn edit_points_are_sorted_unique_stops() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.editPoints([{t_s:30}], 10, 90, 100).map(p => p.t_s)"
        ),
        "[0,10,30,90,100]"
    );
}

#[test]
fn clip_titles_use_twelve_hour_time() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.formatClipTitle(5, 11, 22, 25)"),
        "Jun 11 · 10:25 PM"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.formatClipTitle(0, 1, 0, 5)"),
        "Jan 1 · 12:05 AM"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.formatClipTitle(11, 31, 12, 0)"),
        "Dec 31 · 12:00 PM"
    );
}

#[test]
fn clip_kind_distinguishes_trims_from_replays() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.clipKind('clip_20260612_212006.mp4')"),
        "replay"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.clipKind('clip_20260612_212006_trim_001000_002000.mp4')"
        ),
        "trim"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.clipKind('session_1781377615.mp4')"),
        "session"
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.clipKind('')"), "replay");
}

#[test]
fn clip_kind_prefers_backend_kind_for_renamed_clips() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.clipKind({ name: 'Ranked win.mp4', kind: 'session' })"
        ),
        "session"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.clipKind({ name: 'Ranked win.mp4', kind: 'trim' })"
        ),
        "trim"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.clipKind({ name: 'Highlights.mp4', kind: 'compilation' })"
        ),
        "compilation"
    );
}

#[test]
fn gallery_card_preview_prefers_custom_title() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.galleryCardPreview({ name: 'session_123.mp4', title: 'Ranked win vs Lux', markers: {} }, 'session', 'Jul 2 · 7:30 PM')"
        ),
        r#"{"title":"Ranked win vs Lux","titleSource":"clip","summary":""}"#
    );
}

#[test]
fn marker_digest_collapses_categories() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        "const D = [{ kind: 'ChampionKill' }, { kind: 'ChampionKill' }, { kind: 'DragonKill' }];",
    ))
    .expect("define markers");
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerDigest(D)"),
        "2 kills · 1 objective"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerDigest([{ kind: 'Multikill' }])"),
        "1 spree"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.markerDigest([{ kind: 'ChampionDeath' }, { kind: 'ChampionDeath' }])"
        ),
        "2 deaths"
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.markerDigest([])"), "");
}

#[test]
fn player_summary_label_formats_champion_kda() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.playerSummaryLabel({ champion_name: 'Nautilus', kills: 3, deaths: 4, assists: 23 })"
        ),
        "Nautilus | 3/4/23"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.playerSummaryLabel({ champion_name: '  Ahri ', kills: '2', deaths: null, assists: -1 })"
        ),
        "Ahri | 2/0/0"
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.playerSummaryLabel(null)"), "");
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.playerSummaryLabel({ champion_name: '   ', kills: 1, deaths: 2, assists: 3 })"
        ),
        ""
    );
}

#[test]
fn player_summary_fields_format_declarative_metadata() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const SUMMARY = { champion_name: 'Nautilus', kills: 3, deaths: 4, assists: 23 };
        const FIELDS = [
          {
            type: 'portrait',
            source: 'player_summary.champion_name',
            label: 'Champion',
            asset_template: 'assets/champions/{assetKey}.png'
          },
          { type: 'champion', source: 'player_summary.champion_name', label: 'Champion' },
          { type: 'kda', label: 'K/D/A' },
          { type: 'stat', source: 'player_summary.kills', label: 'Kills' },
          { type: 'stat', source: 'player_summary.creep_score', label: 'CS' }
        ];
        "#,
    ))
    .expect("define summary fields");

    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.playerSummaryFields(SUMMARY, FIELDS)"),
        r#"[{"type":"portrait","label":"Champion","value":"Nautilus","assetKey":"nautilus","asset":"assets/champions/nautilus.png"},{"type":"champion","label":"Champion","value":"Nautilus"},{"type":"kda","label":"K/D/A","value":"3/4/23"},{"type":"stat","label":"Kills","value":"3"}]"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.playerSummaryFields(null, FIELDS)"),
        "[]"
    );
}

#[test]
fn player_summary_fields_resolve_data_dragon_portraits() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const FIELDS = [{
          type: 'portrait',
          source: 'player_summary.champion_name',
          label: 'Champion',
          asset_provider: 'riot_data_dragon_champion_square',
          asset_key_format: 'data_dragon_champion',
          asset_aliases: { wukong: 'MonkeyKing' }
        }];
        const OPTIONS = { data_dragon: { version: '16.13.1' } };
        "#,
    ))
    .expect("define data dragon fields");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.playerSummaryFields({ champion_name: 'Nautilus', kills: 3, deaths: 4, assists: 23 }, FIELDS, OPTIONS)"
        ),
        r#"[{"type":"portrait","label":"Champion","value":"Nautilus","assetKey":"Nautilus","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Nautilus.png"}]"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.playerSummaryFields({ champion_name: 'Wukong', kills: 1, deaths: 0, assists: 2 }, FIELDS, OPTIONS)"
        ),
        r#"[{"type":"portrait","label":"Champion","value":"Wukong","assetKey":"MonkeyKing","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/MonkeyKing.png"}]"#
    );
}

#[test]
fn player_summary_fields_format_rich_league_metadata() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const SUMMARY = {
          champion_name: "Vel'Koz",
          kills: 11,
          deaths: 19,
          assists: 34,
          summoner_spells: [
            { name: 'Ignite', asset_key: 'SummonerDot' },
            { name: 'Flash', asset_key: 'SummonerFlash' }
          ],
          items: [
            { id: 1056, name: "Doran's Ring" },
            { id: 3020, name: "Sorcerer's Shoes" },
            { id: 6655, name: "Luden's Companion" },
            { id: 3089, name: "Rabadon's Deathcap" }
          ]
        };
        const FIELDS = [
          {
            type: 'summoner_spells',
            source: 'player_summary.summoner_spells',
            label: 'Summoner spells',
            asset_provider: 'riot_data_dragon_summoner_spell'
          },
          { type: 'kda', secondary: 'kda_ratio' },
          {
            type: 'item_build',
            source: 'player_summary.items',
            label: 'Build',
            asset_provider: 'riot_data_dragon_item'
          }
        ];
        const OPTIONS = { data_dragon: { version: '16.13.1' } };
        "#,
    ))
    .expect("define rich summary fields");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.playerSummaryFields(SUMMARY, FIELDS, OPTIONS)"
        ),
        r#"[{"type":"summoner_spells","label":"Summoner spells","items":[{"value":"Ignite","assetKey":"SummonerDot","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/spell/SummonerDot.png"},{"value":"Flash","assetKey":"SummonerFlash","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/spell/SummonerFlash.png"}]},{"type":"kda","label":"","value":"11/19/34","secondary":"2.37 KDA"},{"type":"item_build","label":"Build","items":[{"value":"Doran's Ring","assetKey":"1056","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/item/1056.png"},{"value":"Sorcerer's Shoes","assetKey":"3020","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/item/3020.png"},{"value":"Luden's Companion","assetKey":"6655","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/item/6655.png"},{"value":"Rabadon's Deathcap","assetKey":"3089","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/item/3089.png"}]}]"#
    );
}

#[test]
fn player_summary_fields_maps_hexflash_sidecar_to_flash_asset() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const SUMMARY = {
          summoner_spells: [
            { name: 'Ignite', asset_key: 'SummonerDot' },
            {
              name: 'Hexflash',
              asset_key: 'SummonerFlashPerksHextechFlashtraptionV2'
            }
          ]
        };
        const FIELDS = [
          {
            type: 'summoner_spells',
            source: 'player_summary.summoner_spells',
            label: 'Summoner spells',
            asset_provider: 'riot_data_dragon_summoner_spell'
          }
        ];
        const OPTIONS = { data_dragon: { version: '16.13.1' } };
        "#,
    ))
    .expect("define hexflash summary fields");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.playerSummaryFields(SUMMARY, FIELDS, OPTIONS)"
        ),
        r#"[{"type":"summoner_spells","label":"Summoner spells","items":[{"value":"Ignite","assetKey":"SummonerDot","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/spell/SummonerDot.png"},{"value":"Hexflash","assetKey":"SummonerFlash","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/spell/SummonerFlash.png"}]}]"#
    );
}

#[test]
fn gallery_card_preview_uses_declarative_title_and_icon() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const CARD_CLIP = {
          markers: {
            player_summary: {
              champion_name: "Vel'Koz",
              kills: 11,
              deaths: 19,
              assists: 34,
              creep_score: 204,
              game_time_s: 1800
            }
          }
        };
        const CARD_PRESENTATION = {
          data_dragon: { version: '16.13.1' },
          gallery: {
            summary: 'player_summary_kda',
            card: {
              title: 'summary_for_full_session',
              title_format: {
                type: 'player_summary_stats',
                separator: ' | ',
                stats: [
                  { type: 'kda' },
                  { type: 'cs_per_min', label: 'CS/min' }
                ]
              },
              icon: {
                type: 'portrait',
                source: 'player_summary.champion_name',
                label: 'Champion',
                asset_provider: 'riot_data_dragon_champion_square',
                asset_key_format: 'data_dragon_champion',
                asset_aliases: { "vel'koz": 'Velkoz' }
              }
            }
          }
        };
        "#,
    ))
    .expect("define gallery card preview");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.galleryCardPreview(CARD_CLIP, 'session', 'Jun 28 · 12:15 PM', CARD_PRESENTATION, { data_dragon: CARD_PRESENTATION.data_dragon })"
        ),
        r#"{"title":"11/19/34 | 6.8 CS/min","titleSource":"summary","summary":"Vel'Koz | 11/19/34","icon":{"type":"portrait","url":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Velkoz.png","label":"Vel'Koz"}}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.galleryCardPreview(CARD_CLIP, 'replay', 'Jun 28 · 12:15 PM', CARD_PRESENTATION, { data_dragon: CARD_PRESENTATION.data_dragon })"
        ),
        r#"{"title":"Jun 28 · 12:15 PM","titleSource":"clip","summary":"Vel'Koz | 11/19/34","icon":{"type":"portrait","url":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Velkoz.png","label":"Vel'Koz"}}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.galleryCardPreview({ markers: { player_summary: { champion_name: \"Vel'Koz\", kills: 11, deaths: 19, assists: 34 } } }, 'session', 'Jun 28 · 12:15 PM', CARD_PRESENTATION, { data_dragon: CARD_PRESENTATION.data_dragon })"
        ),
        r#"{"title":"11/19/34","titleSource":"summary","summary":"Vel'Koz | 11/19/34","icon":{"type":"portrait","url":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Velkoz.png","label":"Vel'Koz"}}"#
    );
}

#[test]
fn gallery_card_preview_accepts_plugin_asset_icons() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const ASSET_PRESENTATION = {
          gallery: {
            card: {
              title: 'clip',
              icon: {
                type: 'asset',
                src: 'data:image/png;base64,cGx1Z2luLWxvZ28=',
                label: 'Arena logo'
              }
            }
          }
        };
        "#,
    ))
    .expect("define gallery card asset icon");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.galleryCardPreview({ name: 'Named clip', markers: {} }, 'trim', 'Custom title', ASSET_PRESENTATION)"
        ),
        r#"{"title":"Named clip","titleSource":"clip","summary":"","icon":{"type":"asset","url":"data:image/png;base64,cGx1Z2luLWxvZ28=","label":"Arena logo"}}"#
    );
}

#[test]
fn game_event_rail_item_formats_duel_with_data_dragon_portraits() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const RAIL_SUMMARY = {
          player_name: 'dain',
          team: 'ORDER',
          participants: [
            { player_name: 'dain', champion_name: 'Nautilus', team: 'ORDER' },
            { player_name: 'Soupmaster', champion_name: 'Ahri', team: 'CHAOS' }
          ]
        };
        const RAIL_PRESENTATION = {
          marker_kinds: {
            ChampionKill: {
              category: 'kill',
              icon: 'data:image/png;base64,a2lsbA==',
              rail: { layout: 'duel', allegiance: 'friendly' }
            }
          }
        };
        const RAIL_OPTIONS = { data_dragon: { version: '16.13.1' } };
        "#,
    ))
    .expect("define rail inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'ChampionKill', actor: 'dain', victim: 'Soupmaster', t_s: 162 }, RAIL_SUMMARY, RAIL_PRESENTATION, RAIL_OPTIONS)"
        ),
        r#"{"layout":"duel","kind":"ChampionKill","category":"kill","allegiance":"friendly","label":"Champion Kill","text":"Champion Kill · dain","icon":"data:image/png;base64,a2lsbA==","actor":{"name":"dain","champion":"Nautilus","team":"ORDER","assetKey":"Nautilus","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Nautilus.png","initials":"DA","local":true},"victim":{"name":"Soupmaster","champion":"Ahri","team":"CHAOS","assetKey":"Ahri","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Ahri.png","initials":"SO","local":false}}"#
    );
}

#[test]
fn game_event_rail_item_marks_deaths_enemy() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const DEATH_SUMMARY = {
          player_name: 'dain',
          team: 'ORDER',
          participants: [
            { player_name: 'dain', champion_name: 'Nautilus', team: 'ORDER' },
            { player_name: 'Kcrystal', champion_name: 'Zed', team: 'CHAOS' }
          ]
        };
        const DEATH_PRESENTATION = {
          marker_kinds: {
            ChampionDeath: {
              category: 'death',
              icon: 'data:image/png;base64,ZGVhdGg=',
              rail: { layout: 'duel', allegiance: 'enemy' }
            }
          }
        };
        const DEATH_OPTIONS = { data_dragon: { version: '16.13.1' } };
        "#,
    ))
    .expect("define death rail inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'ChampionDeath', actor: 'Kcrystal', victim: 'dain', t_s: 160 }, DEATH_SUMMARY, DEATH_PRESENTATION, DEATH_OPTIONS)"
        ),
        r#"{"layout":"duel","kind":"ChampionDeath","category":"death","allegiance":"enemy","label":"Champion Death","text":"Champion Death · Kcrystal","icon":"data:image/png;base64,ZGVhdGg=","actor":{"name":"Kcrystal","champion":"Zed","team":"CHAOS","assetKey":"Zed","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Zed.png","initials":"KC","local":false},"victim":{"name":"dain","champion":"Nautilus","team":"ORDER","assetKey":"Nautilus","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Nautilus.png","initials":"DA","local":true}}"#
    );
}

#[test]
fn game_event_rail_item_prefers_event_rail_icons_over_timeline_marker_icons() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const RAIL_ICON_SUMMARY = {
          player_name: 'dain',
          team: 'ORDER',
          participants: [
            { player_name: 'dain', champion_name: 'Nautilus', team: 'ORDER' },
            { player_name: 'Kcrystal', champion_name: 'Zed', team: 'CHAOS' }
          ]
        };
        const RAIL_ICON_PRESENTATION = {
          marker_kinds: {
            ChampionDeath: {
              category: 'death',
              icon: 'data:image/png;base64,dGltZWxpbmU=',
              rail: { layout: 'duel', allegiance: 'enemy' }
            }
          },
          event_rail: {
            icons: {
              ChampionDeath: 'data:image/png;base64,cmFpbA=='
            }
          }
        };
        "#,
    ))
    .expect("define event rail icon inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'ChampionDeath', actor: 'Kcrystal', victim: 'dain', t_s: 160 }, RAIL_ICON_SUMMARY, RAIL_ICON_PRESENTATION, {})"
        ),
        r#"{"layout":"duel","kind":"ChampionDeath","category":"death","allegiance":"enemy","label":"Champion Death","text":"Champion Death · Kcrystal","icon":"data:image/png;base64,cmFpbA==","actor":{"name":"Kcrystal","champion":"Zed","team":"CHAOS","assetKey":"Zed","initials":"KC","local":false},"victim":{"name":"dain","champion":"Nautilus","team":"ORDER","assetKey":"Nautilus","initials":"DA","local":true}}"#
    );
}

#[test]
fn game_event_rail_item_uses_manifest_rail_layout_and_allegiance() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const CUSTOM_RAIL_SUMMARY = {
          player_name: 'dain',
          team: 'ORDER',
          participants: [
            { player_name: 'dain', champion_name: 'Nautilus', team: 'ORDER' },
            { player_name: 'Kcrystal', champion_name: 'Zed', team: 'CHAOS' }
          ]
        };
        const CUSTOM_RAIL_PRESENTATION = {
          marker_kinds: {
            CustomElimination: {
              category: 'kill',
              icon: 'data:image/png;base64,Y3VzdG9t',
              rail: {
                layout: 'duel',
                allegiance: 'actor_team'
              }
            }
          }
        };
        "#,
    ))
    .expect("define custom rail inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'CustomElimination', actor: 'Kcrystal', victim: 'dain', t_s: 160 }, CUSTOM_RAIL_SUMMARY, CUSTOM_RAIL_PRESENTATION, {})"
        ),
        r#"{"layout":"duel","kind":"CustomElimination","category":"kill","allegiance":"enemy","label":"Custom Elimination","text":"Custom Elimination · Kcrystal","icon":"data:image/png;base64,Y3VzdG9t","actor":{"name":"Kcrystal","champion":"Zed","team":"CHAOS","assetKey":"Zed","initials":"KC","local":false},"victim":{"name":"dain","champion":"Nautilus","team":"ORDER","assetKey":"Nautilus","initials":"DA","local":true}}"#
    );
}

#[test]
fn game_event_rail_item_formats_actor_objectives_with_portrait_and_icon() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const OBJECTIVE_SUMMARY = {
          player_name: 'dain',
          team: 'ORDER',
          participants: [
            { player_name: 'dain', champion_name: 'Nautilus', team: 'ORDER' },
            { player_name: 'Jinmee', champion_name: 'Ezreal', team: 'ORDER' }
          ]
        };
        const OBJECTIVE_PRESENTATION = {
          marker_kinds: {
            TurretKilled: {
              category: 'structure',
              icon: 'data:image/png;base64,dHVycmV0',
              rail: { layout: 'actor_event', allegiance: 'actor_team' }
            }
          }
        };
        const OBJECTIVE_OPTIONS = { data_dragon: { version: '16.13.1' } };
        "#,
    ))
    .expect("define objective rail inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'TurretKilled', actor: 'Jinmee', t_s: 445 }, OBJECTIVE_SUMMARY, OBJECTIVE_PRESENTATION, OBJECTIVE_OPTIONS)"
        ),
        r#"{"layout":"actor_event","kind":"TurretKilled","category":"structure","allegiance":"friendly","label":"Turret Killed","text":"Turret Killed · Jinmee","icon":"data:image/png;base64,dHVycmV0","actor":{"name":"Jinmee","champion":"Ezreal","team":"ORDER","assetKey":"Ezreal","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Ezreal.png","initials":"JI","local":false}}"#
    );
}

#[test]
fn game_event_rail_item_formats_herald_with_event_rail_icon() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const HERALD_SUMMARY = {
          player_name: 'dain',
          team: 'ORDER',
          participants: [
            { player_name: 'dain', champion_name: 'Nautilus', team: 'ORDER' },
            { player_name: 'Jinmee', champion_name: 'Ezreal', team: 'ORDER' }
          ]
        };
        const HERALD_PRESENTATION = {
          marker_kinds: {
            HeraldKill: {
              category: 'objective',
              rail: { layout: 'actor_event', allegiance: 'actor_team' }
            }
          },
          event_rail: {
            icons: {
              HeraldKill: 'data:image/png;base64,aGVyYWxk'
            }
          }
        };
        const HERALD_OPTIONS = { data_dragon: { version: '16.13.1' } };
        "#,
    ))
    .expect("define herald rail inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'HeraldKill', actor: 'Jinmee', t_s: 812 }, HERALD_SUMMARY, HERALD_PRESENTATION, HERALD_OPTIONS)"
        ),
        r#"{"layout":"actor_event","kind":"HeraldKill","category":"objective","allegiance":"friendly","label":"Herald Kill","text":"Herald Kill · Jinmee","icon":"data:image/png;base64,aGVyYWxk","actor":{"name":"Jinmee","champion":"Ezreal","team":"ORDER","assetKey":"Ezreal","asset":"https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Ezreal.png","initials":"JI","local":false}}"#
    );
}

#[test]
fn game_event_rail_item_keeps_objective_icon_when_actor_is_not_a_participant() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const MINION_OBJECTIVE_SUMMARY = {
          player_name: 'dain',
          team: 'ORDER',
          participants: [
            { player_name: 'dain', champion_name: 'Nautilus', team: 'ORDER' }
          ]
        };
        const MINION_OBJECTIVE_PRESENTATION = {
          marker_kinds: {
            TurretKilled: {
              category: 'structure',
              icon: 'data:image/png;base64,dHVycmV0',
              rail: { layout: 'actor_event', allegiance: 'actor_team' }
            }
          },
          event_rail: {
            actor_icons: [
              { prefix: 'Minion_T100', name: 'Minion', asset: 'data:image/png;base64,bWluaW9uQg==' },
              { prefix: 'Minion_T200', name: 'Minion', asset: 'data:image/png;base64,bWluaW9uUg==' }
            ]
          }
        };
        "#,
    ))
    .expect("define minion objective rail inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'TurretKilled', actor: 'Minion_T200LS29N0', t_s: 931 }, MINION_OBJECTIVE_SUMMARY, MINION_OBJECTIVE_PRESENTATION, {})"
        ),
        r#"{"layout":"actor_event","kind":"TurretKilled","category":"structure","allegiance":"neutral","label":"Turret Killed","text":"Turret Killed · Minion_T200LS29N0","icon":"data:image/png;base64,dHVycmV0","actor":{"name":"Minion","asset":"data:image/png;base64,bWluaW9uUg==","initials":"MI","local":false}}"#
    );
}

#[test]
fn game_event_rail_item_falls_back_without_participants() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"
        const FALLBACK_PRESENTATION = {
          marker_kinds: {
            ChampionKill: {
              category: 'kill',
              icon: 'data:image/png;base64,a2lsbA==',
              rail: { layout: 'duel', allegiance: 'friendly' }
            }
          }
        };
        "#,
    ))
    .expect("define fallback rail inputs");

    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.gameEventRailItem({ kind: 'ChampionKill', actor: 'dain', victim: 'Soupmaster', t_s: 162 }, null, FALLBACK_PRESENTATION, {})"
        ),
        r#"{"layout":"text","kind":"ChampionKill","category":"kill","allegiance":"friendly","label":"Champion Kill","text":"Champion Kill · dain","icon":"data:image/png;base64,a2lsbA=="}"#
    );
}

#[test]
fn security_scan_session_groups_accept_object_property_names() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.sessionGroups(['__proto__','constructor','toString','hasOwnProperty'].map((session, i) => ({session, modified_unix:i}))).map(g => g.label)"),
        r#"["hasOwnProperty","toString","constructor","__proto__"]"#
    );
}

#[test]
fn session_groups_bucket_and_sort_by_newest() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"const C = [
            { path: "c.mp4", session: "2026-06-12 14-30", modified_unix: 100 },
            { path: "a.mp4", session: null, modified_unix: 50 },
            { path: "d.mp4", session: "2026-06-12 14-30", modified_unix: 200 },
            { path: "b.mp4", session: "2026-06-11 09-00", modified_unix: 150 },
        ];"#,
    ))
    .expect("define clips");
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.sessionGroups(C).map(g => g.label)"),
        r#"["2026-06-12 14-30","2026-06-11 09-00","Earlier"]"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.sessionGroups(C)[0].clips.map(c => c.path)"
        ),
        r#"["d.mp4","c.mp4"]"#
    );
    assert_eq!(eval_json(&mut ctx, "PlayerCore.sessionGroups([])"), "[]");
}

#[test]
fn fullscreen_key_maps_to_review_fullscreen() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.keyIntent('KeyF', false)"),
        r#"{"kind":"toggle-fullscreen"}"#
    );
}

#[test]
fn overlay_pins_while_paused_and_fades_when_idle() {
    let mut ctx = player_core_context();
    // Paused: always visible, no matter how stale the activity.
    assert_eq!(
        eval(&mut ctx, "PlayerCore.overlayVisible(true, 999999)"),
        "true"
    );
    // Playing with fresh pointer activity: visible.
    assert_eq!(
        eval(&mut ctx, "PlayerCore.overlayVisible(false, 500)"),
        "true"
    );
    // Playing and idle past the threshold: hidden.
    assert_eq!(
        eval(&mut ctx, "PlayerCore.overlayVisible(false, 2500)"),
        "false"
    );
    assert_eq!(eval(&mut ctx, "PlayerCore.OVERLAY_HIDE_MS"), "2000");
}

#[test]
fn shared_constants_are_exposed() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, "PlayerCore.MIN_TRIM_GAP_S"), "0.1");
    assert_eq!(eval(&mut ctx, "PlayerCore.MARKER_EPSILON_S"), "0.05");
    assert_eq!(eval(&mut ctx, "PlayerCore.MIN_VIEW_SPAN_S"), "1");
    assert_eq!(eval(&mut ctx, "PlayerCore.DEFAULT_FOLLOW_MODE"), "page");
    assert_eq!(eval(&mut ctx, "PlayerCore.SNAP_THRESHOLD_PX"), "8");
    assert_eq!(
        eval(&mut ctx, "Math.round(PlayerCore.DEFAULT_FINE_STEP_S * 1e6)"),
        "16667"
    );
}

#[test]
fn display_bounds_cover_the_virtual_desktop() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"const DISPLAYS = [
            { id: 'DISPLAY1', name: 'Display 1', x: -1280, y: 120, width: 1280, height: 720, is_primary: false },
            { id: 'DISPLAY2', name: 'Display 2', x: 0, y: 0, width: 1920, height: 1080, is_primary: true },
        ];"#,
    ))
    .expect("define displays");

    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.displayBounds(DISPLAYS)"),
        r#"{"x":-1280,"y":0,"width":3200,"height":1080}"#
    );
}

#[test]
fn display_map_layout_fits_displays_into_viewport() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"const DISPLAYS = [
            { id: 'DISPLAY1', name: 'Display 1', x: 0, y: 0, width: 1920, height: 1080, is_primary: true },
            { id: 'DISPLAY2', name: 'Display 2', x: 1920, y: 0, width: 2560, height: 1440, is_primary: false },
        ];
        const LAYOUT = PlayerCore.displayMapLayout(DISPLAYS, 500, 250, 10);"#,
    ))
    .expect("define layout");

    assert_eq!(
        eval_json(&mut ctx, "LAYOUT.bounds"),
        r#"{"x":0,"y":0,"width":4480,"height":1440}"#
    );
    assert_eq!(eval(&mut ctx, "Math.round(LAYOUT.scale * 1000)"), "107");
    assert_eq!(eval(&mut ctx, "Math.round(LAYOUT.displays[1].left)"), "216");
    assert_eq!(
        eval(&mut ctx, "Math.round(LAYOUT.displays[1].width)"),
        "274"
    );
}

#[test]
fn display_map_height_scales_with_virtual_desktop_shape() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"const WIDE_STACK = [
            { id: 'DISPLAY2', name: 'Display 2', x: 0, y: 0, width: 5120, height: 1440, is_primary: true },
            { id: 'DISPLAY1', name: 'Display 1', x: 1920, y: 1440, width: 1920, height: 1080, is_primary: false },
        ];
        const SINGLE = [
            { id: 'DISPLAY1', name: 'Display 1', x: 0, y: 0, width: 1920, height: 1080, is_primary: true },
        ];"#,
    ))
    .expect("define displays");

    assert_eq!(
        eval(
            &mut ctx,
            "Math.round(PlayerCore.displayMapHeight(SINGLE, 620))"
        ),
        "358"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "Math.round(PlayerCore.displayMapHeight(WIDE_STACK, 620))"
        ),
        "315"
    );
}

#[test]
fn audio_sidecar_output_routes_only_the_selected_logical_source() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            r#"
            (() => ({
              direct: PlayerCore.reviewAudioOutputDecision('direct', false, 0.6),
              sidecars: PlayerCore.reviewAudioOutputDecision('sidecars', false, 1.4),
              muted: PlayerCore.reviewAudioOutputDecision('muted', false, -0.2),
              userMuted: PlayerCore.reviewAudioOutputDecision('direct', true, 0.8),
              zeroVolume: PlayerCore.reviewAudioOutputDecision('sidecars', false, 0),
              unknown: PlayerCore.reviewAudioOutputDecision('other', false, 0.5),
            }))()
            "#,
        ),
        r#"{"direct":{"videoMuted":false,"sidecarMuted":true,"volume":0.6},"sidecars":{"videoMuted":true,"sidecarMuted":false,"volume":1},"muted":{"videoMuted":true,"sidecarMuted":true,"volume":0},"userMuted":{"videoMuted":true,"sidecarMuted":true,"volume":0.8},"zeroVolume":{"videoMuted":true,"sidecarMuted":true,"volume":0},"unknown":{"videoMuted":true,"sidecarMuted":true,"volume":0.5}}"#
    );
}

#[test]
fn region_helpers_set_align_and_clamp_to_display() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(
        r#"const DISPLAY = { id: 'DISPLAY2', name: 'Display 2', x: 1920, y: -120, width: 2560, height: 1440, is_primary: false };
        const FULL = PlayerCore.regionForDisplay(DISPLAY);
        const SMALL = { display_id: 'DISPLAY2', x: 2000, y: 0, width: 800, height: 450 };"#,
    ))
    .expect("define display and region");

    assert_eq!(
        eval_json(&mut ctx, "FULL"),
        r#"{"display_id":"DISPLAY2","x":1920,"y":-120,"width":2560,"height":1440}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.alignRegion(SMALL, DISPLAY, 'left')"),
        r#"{"display_id":"DISPLAY2","x":1920,"y":0,"width":800,"height":450}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.alignRegion(SMALL, DISPLAY, 'right')"),
        r#"{"display_id":"DISPLAY2","x":3680,"y":0,"width":800,"height":450}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.alignRegion(SMALL, DISPLAY, 'top')"),
        r#"{"display_id":"DISPLAY2","x":2000,"y":-120,"width":800,"height":450}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.alignRegion(SMALL, DISPLAY, 'bottom')"),
        r#"{"display_id":"DISPLAY2","x":2000,"y":870,"width":800,"height":450}"#
    );
    assert_eq!(
        eval_json(&mut ctx, "PlayerCore.alignRegion(SMALL, DISPLAY, 'center')"),
        r#"{"display_id":"DISPLAY2","x":2800,"y":375,"width":800,"height":450}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.clampRegionToDisplay({ display_id: 'DISPLAY2', x: 1000, y: -900, width: 4000, height: 2000 }, DISPLAY)"
        ),
        r#"{"display_id":"DISPLAY2","x":1920,"y":-120,"width":2560,"height":1440}"#
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "PlayerCore.clampRegionToDisplay({ display_id: 'DISPLAY2', x: 2000, y: 0, width: 801, height: 451 }, DISPLAY)"
        ),
        r#"{"display_id":"DISPLAY2","x":2000,"y":0,"width":800,"height":450}"#
    );
}

// --- Settlement vs user reposition (plan 2026-07-26-review-audio-settlement) ---

/// A `seeked` from the initial source assignment must not be treated as a user
/// reposition. Traced on a warm cache, the settlement's forced sidecar seek
/// re-seeked already-audible sidecars backward ~20 ms for no correction: the drift
/// was far inside the old 0.5 s hard-seek tolerance and the element landed
/// back where it started. That was the audible repeat at the start of every clip.
#[test]
fn settlement_seeks_are_distinguished_from_user_repositions() {
    let mut ctx = player_core_context();

    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.beginSourceAssignment(PlayerCore.createLogicalSeekState(), 1, 0, 30).targetSource"
        ),
        "assignment"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.requestLogicalSeek(PlayerCore.beginSourceAssignment(PlayerCore.createLogicalSeekState(), 1, 0, 30), 12, 30).targetSource"
        ),
        "user"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "(() => { let s = PlayerCore.beginSourceAssignment(PlayerCore.createLogicalSeekState(), 1, 0, 30); s = PlayerCore.metadataSeekDecision(s, 1, 30).state; const d = PlayerCore.seekedDecision(s, 1, 0, 30); return { confirmed: d.confirmed, source: d.confirmedSource }; })()"
        ),
        "{\"confirmed\":true,\"source\":\"assignment\"}"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "(() => { let s = PlayerCore.beginSourceAssignment(PlayerCore.createLogicalSeekState(), 1, 0, 30); s = PlayerCore.metadataSeekDecision(s, 1, 30).state; s = PlayerCore.requestLogicalSeek(s, 12, 30); const d = PlayerCore.seekedDecision(s, 1, 12, 30); return { confirmed: d.confirmed, source: d.confirmedSource }; })()"
        ),
        "{\"confirmed\":true,\"source\":\"user\"}"
    );
}

/// `beginSourceAssignment` deliberately carries a pending logical target across a
/// source replacement. If that target came from the user, its provenance must
/// survive, or a replacement silently downgrades a real reposition to settlement
/// and skips the realignment the user asked for.
#[test]
fn source_replacement_preserves_user_seek_provenance() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(
            &mut ctx,
            "(() => { let s = PlayerCore.requestLogicalSeek(PlayerCore.createLogicalSeekState(), 12, 60); s = PlayerCore.beginSourceAssignment(s, 2, 0, 60); return s.targetSource; })()"
        ),
        "user"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "(() => { let s = PlayerCore.requestLogicalSeek(PlayerCore.createLogicalSeekState(), 12, 60); s = PlayerCore.beginSourceAssignment(s, 2, 0, 60); return s.targetTime; })()"
        ),
        "12"
    );
}

/// A late `seeked` for a superseded target must not confirm the newer one: it
/// re-applies the current target and leaves provenance intact, so only the real
/// arrival confirms it.
#[test]
fn a_stale_seek_completion_cannot_confirm_a_newer_user_target() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "(() => { let s = PlayerCore.beginSourceAssignment(PlayerCore.createLogicalSeekState(), 1, 0, 30); s = PlayerCore.metadataSeekDecision(s, 1, 30).state; s = PlayerCore.requestLogicalSeek(s, 12, 30); const d = PlayerCore.seekedDecision(s, 1, 0, 30); return { confirmed: d.confirmed, source: d.confirmedSource, applyTime: d.applyTime, targetSource: d.state.targetSource }; })()"
        ),
        "{\"confirmed\":false,\"source\":null,\"applyTime\":12,\"targetSource\":\"user\"}"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "(() => { let s = PlayerCore.beginSourceAssignment(PlayerCore.createLogicalSeekState(), 1, 0, 30); s = PlayerCore.metadataSeekDecision(s, 1, 30).state; s = PlayerCore.requestLogicalSeek(s, 12, 30); s = PlayerCore.seekedDecision(s, 1, 0, 30).state; const d = PlayerCore.seekedDecision(s, 1, 12, 30); return { confirmed: d.confirmed, source: d.confirmedSource }; })()"
        ),
        "{\"confirmed\":true,\"source\":\"user\"}"
    );
}


// --- Audio output reducer (plan 2026-11-29-review-audio-alignment, Slice 0) ---
//
// Every property runs twice: against the real reducer (must hold) and against one
// targeted mutant that breaks exactly the behavior the property exists to pin (must
// be rejected). A property that a deliberately-wrong reducer passes proves nothing.

/// Loads player-core plus `AudioProps` (the properties) and `AudioImpls` (the real
/// reducer surface and one mutant per property).
fn audio_output_props_context() -> Context {
    let mut ctx = player_core_context();
    let harness = r#"
    globalThis.AudioImpls = (() => {
      const Real = {
        create: () => PlayerCore.createAudioOutputState(),
        reduce: (s, e) => PlayerCore.audioOutputReduce(s, e),
        map: (s) => PlayerCore.audioOutputMap(s),
        audit: (p, n, ctx) => PlayerCore.audioOutputAudit(p, n, ctx),
      };
      const withReduce = (reduce) => Object.assign({}, Real, { reduce });
      const withMap = (map) => Object.assign({}, Real, { map });
      return {
        Real,
        // A pending (prepared, unpromoted) instance follows the active decision.
        PendingAudible: withMap((s) => {
          const m = Real.map(s);
          const active = Object.keys(m.sidecars).find((k) => s.instances[k].role === 'active');
          for (const [k, inst] of Object.entries(s.instances)) {
            if (inst.role === 'pending' && active) m.sidecars[k] = Object.assign({}, m.sidecars[active]);
          }
          return m;
        }),
        // Promotion keeps the previous active set alive and audible.
        NonAtomicPromote: withReduce((s, e) => {
          if (e.type !== 'promote') return Real.reduce(s, e);
          const keep = Object.entries(s.instances).filter(([, i]) => i.role === 'active');
          const out = Real.reduce(s, e);
          for (const [k, i] of keep) out.state.instances[k] = Object.assign({}, i);
          out.commands = out.commands.filter((c) => c.type !== 'dispose');
          return out;
        }),
        // Clearing sidecars changes the mode but leaves the active elements alive.
        ClearLeaksActive: withReduce((s, e) => {
          if (e.type !== 'clearSidecars') return Real.reduce(s, e);
          const out = Real.reduce(s, e);
          for (const [k, i] of Object.entries(s.instances)) {
            if (i.role === 'active') out.state.instances[k] = Object.assign({}, i);
          }
          out.commands = out.commands.filter((c) => c.type !== 'dispose');
          return out;
        }),
        // Registering an existing key silently replaces the instance.
        RegisterOverwrites: withReduce((s, e) => {
          if (e.type !== 'register' || !s.instances[e.key]) return Real.reduce(s, e);
          const next = JSON.parse(JSON.stringify(s));
          next.instances[e.key] = { trackId: e.trackId, path: e.path, role: 'pending' };
          return { state: next, commands: [] };
        }),
        // The audit records mutes only.
        AuditMutesOnly: Object.assign({}, Real, {
          audit: (p, n, ctx) => Real.audit(p, n, ctx).filter((entry) => entry.to === true),
        }),
        // --- Slice 1 mutants ---
        // The seek gate never claims: every alignment is dropped after each transition.
        SkipClaim: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          for (const inst of Object.values(out.state.instances)) inst.alignment = null;
          return out;
        }),
        // The clearing rule trusts a sidecar that is still seeking.
        IgnoresSidecarSeeking: withReduce((s, e) => {
          if (!e.sidecars) return Real.reduce(s, e);
          const sidecars = {};
          for (const [k, v] of Object.entries(e.sidecars)) sidecars[k] = Object.assign({}, v, { seeking: false });
          return Real.reduce(s, Object.assign({}, e, { sidecars }));
        }),
        // The output map ignores claims and the video's seek, as today's code does.
        MapIgnoresClaims: withMap((s) => {
          const plain = Object.assign({}, s, {
            transport: Object.assign({}, s.transport, { videoSeeking: false }),
            instances: Object.fromEntries(Object.entries(s.instances)
              .map(([k, i]) => [k, Object.assign({}, i, { alignment: null })])),
          });
          return Real.map(plain);
        }),
        // A sample taken in the claim's own transition clears it (pre-claim evidence).
        SameTransitionClear: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'videoSeeked' || !e.video || !e.sidecars) return out;
          for (const [k, inst] of Object.entries(out.state.instances)) {
            const sc = e.sidecars[k];
            if (inst.alignment && sc && !sc.seeking && Math.abs(sc.currentTime - e.video.playheadTime) <= 0.025) inst.alignment = null;
          }
          return out;
        }),
        // The tolerance is effectively 1 ms wider than the rule (samples nudged closer).
        OffByBoundary: withReduce((s, e) => {
          if (!e.sidecars || !e.video) return Real.reduce(s, e);
          const sidecars = {};
          for (const [k, v] of Object.entries(e.sidecars)) {
            const d = v.currentTime - e.video.playheadTime;
            sidecars[k] = Object.assign({}, v, { currentTime: v.currentTime - Math.sign(d) * Math.min(Math.abs(d), 0.001) });
          }
          return Real.reduce(s, Object.assign({}, e, { sidecars }));
        }),
        // Recovering a missed `seeked` also clears claims from that same sample.
        RecoveryClears: withReduce((s, e) => {
          const recovering = s.transport && s.transport.videoSeeking && e.video && e.video.seeking === false && e.type !== 'videoSeekStart';
          const out = Real.reduce(s, e);
          if (recovering) for (const inst of Object.values(out.state.instances)) inst.alignment = null;
          return out;
        }),
        // Transport follow restarts an exhausted (ended, shorter) track.
        PlaysExhausted: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'videoPlay' && e.type !== 'videoSeeked') return out;
          for (const [k, inst] of Object.entries(out.state.instances)) {
            if (inst.role === 'active' && !out.commands.some((c) => c.type === 'play' && c.key === k)) out.commands.push({ type: 'play', key: k });
          }
          return out;
        }),
        // A drift correction seeks the element without claiming it (audible seek).
        DriftSeeksAudible: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'driftTick' && e.type !== 'snapshot') return out;
          for (const [k, inst] of Object.entries(out.state.instances)) {
            if (inst.alignment && !(s.instances[k] && s.instances[k].alignment)) inst.alignment = null;
          }
          return out;
        }),
        // Running out of retries clears the claim (unmuting it) instead of rolling back.
        RetryClears: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (!out.commands.some((c) => c.type === 'report' && c.kind === 'rollback')) return out;
          const kept = JSON.parse(JSON.stringify(s));
          for (const inst of Object.values(kept.instances)) inst.alignment = null;
          return { state: kept, commands: [] };
        }),
        // Every event counts toward a claim's retries, as an unrelated drift tick would.
        RetriesOnAnyEvent: withReduce((s, e) => {
          const unrelated = e.type === 'setOutput' || (e.type === 'snapshot' && e.key !== 'a1');
          if (!unrelated || !e.video) return Real.reduce(s, e);
          const first = Real.reduce(s, e);
          const second = Real.reduce(first.state, Object.assign({}, e, { type: 'driftTick' }));
          return { state: second.state, commands: first.commands.concat(second.commands) };
        }),
        // A seek the gate did not see (video sampled seeking, gate open) is not entered.
        NoUnseenSeekEntry: withReduce((s, e) => {
          if (!e.video || (s.transport && s.transport.videoSeeking)) return Real.reduce(s, e);
          return Real.reduce(s, Object.assign({}, e, { video: Object.assign({}, e.video, { seeking: false }) }));
        }),
        // Readiness comes only from `instanceReady`; a playable sample is not trusted.
        ReadyOnlyFromEvent: withReduce((s, e) => {
          if (!e.sidecars) return Real.reduce(s, e);
          const sidecars = {};
          for (const [k, v] of Object.entries(e.sidecars)) {
            sidecars[k] = (s.instances[k] && !s.instances[k].ready) ? Object.assign({}, v, { readyState: Math.min(v.readyState, 2) }) : v;
          }
          return Real.reduce(s, Object.assign({}, e, { sidecars }));
        }),
        // Only `ended` proves a track exhausted (the rule before the clamped-end fix):
        // a sample at its end without `ended` is moved just outside the deadband.
        ExhaustedNeedsEnded: withReduce((s, e) => {
          if (!e.sidecars) return Real.reduce(s, e);
          const sidecars = {};
          for (const [k, v] of Object.entries(e.sidecars)) {
            sidecars[k] = (!v.ended && v.currentTime >= v.duration - 0.025) ? Object.assign({}, v, { currentTime: v.duration - 0.03 }) : v;
          }
          return Real.reduce(s, Object.assign({}, e, { sidecars }));
        }),
        // A source change drops claims in place, leaving the old active set audible.
        SourceChangeClearsClaims: withReduce((s, e) => {
          if (e.type !== 'sourceChanged') return Real.reduce(s, e);
          const next = JSON.parse(JSON.stringify(s));
          next.transport = Object.assign({}, next.transport, { videoSeeking: false, seekTarget: null, playing: false });
          for (const inst of Object.values(next.instances)) inst.alignment = null;
          return { state: next, commands: [] };
        }),
        // --- Slice 2 mutants ---
        // A playing claim seeks to the playhead itself, with no lead.
        NoLead: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (!e.video) return out;
          out.commands = out.commands.map((c) => c.type === 'seek' ? Object.assign({}, c, { time: e.video.playheadTime }) : c);
          return out;
        }),
        // A playing sidecar that is still paused counts as landed.
        IgnoresSidecarPaused: withReduce((s, e) => {
          if (!e.sidecars) return Real.reduce(s, e);
          const sidecars = {};
          for (const [k, v] of Object.entries(e.sidecars)) sidecars[k] = Object.assign({}, v, { paused: false });
          return Real.reduce(s, Object.assign({}, e, { sidecars }));
        }),
        // One lead shared by every instance (the first instance's).
        SharedLead: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          const insts = Object.values(out.state.instances);
          if (insts.length) for (const inst of insts) inst.seekLead = insts[0].seekLead;
          return out;
        }),
        // No end zone: the seek target is clamped short of the end instead.
        ClampsIntoEnd: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          for (const [k, inst] of Object.entries(out.state.instances)) {
            if (inst.alignment && inst.alignment.phase === 'endzone') {
              inst.alignment.phase = 'seeking';
              out.commands.push({ type: 'seek', key: k, time: (e.video ? e.video.playheadTime : 0) });
            }
          }
          return out;
        }),
        // A sidecar seek that never finishes is never retried.
        NoStallRetry: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'driftTick' || !e.sidecars) return out;
          out.commands = out.commands.filter((c) => !(c.type === 'seek' && e.sidecars[c.key] && e.sidecars[c.key].seeking));
          for (const [k, inst] of Object.entries(out.state.instances)) {
            const before = s.instances[k] && s.instances[k].alignment;
            if (before && e.sidecars[k] && e.sidecars[k].seeking) inst.alignment = Object.assign({}, before);
          }
          return out;
        }),
        // A rejection is acted on whatever its playId (stale rejections included).
        IgnoresPlayId: withReduce((s, e) => {
          if (e.type !== 'playRejected' || !s.instances[e.key]) return Real.reduce(s, e);
          return Real.reduce(s, Object.assign({}, e, { playId: s.instances[e.key].lastPlayId }));
        }),
        // An end-zone claim never re-opens, even when room opens up again.
        EndZoneNeverReopens: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          for (const [k, inst] of Object.entries(out.state.instances)) {
            const before = s.instances[k] && s.instances[k].alignment;
            if (before && before.phase === 'endzone' && inst.alignment && inst.alignment.phase !== 'endzone' && e.type !== 'videoPause' && e.type !== 'videoSeekStart') {
              inst.alignment = Object.assign({}, before);
              out.commands = out.commands.filter((c) => c.key !== k);
            }
          }
          return out;
        }),
        // --- Slice 3 mutants ---
        // Promotion as soon as every pending instance is ready, aligned or not (D3).
        PromoteOnReady: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          const r = out.state.request;
          if (!r || r.phase !== 'aligning' || !r.keys.length) return out;
          if (!r.keys.every((k) => out.state.instances[k] && out.state.instances[k].ready)) return out;
          return Real.reduce(out.state, { type: 'promote', keys: r.keys.slice() });
        }),
        // Promotion trusts the claim state and ignores the live samples.
        PromoteIgnoresSamples: withReduce((s, e) => {
          const r = s.request;
          if (!r || !e.sidecars || !e.video) return Real.reduce(s, e);
          const sidecars = Object.assign({}, e.sidecars);
          for (const k of r.keys) {
            const inst = s.instances[k];
            if (inst && inst.settled && !inst.alignment) {
              sidecars[k] = { seeking: false, paused: !s.transport.playing, currentTime: e.video.playheadTime, ended: false, duration: 60, readyState: 4 };
            }
          }
          return Real.reduce(s, Object.assign({}, e, { sidecars, video: Object.assign({}, e.video, { seeking: false }) }));
        }),
        // A stale preparation result is treated as current (creates elements).
        CreatesForStale: withReduce((s, e) => {
          if (e.type !== 'prepareFinished' || !s.request) return Real.reduce(s, e);
          return Real.reduce(Object.assign({}, s, { prep: { inFlight: s.request.id } }), Object.assign({}, e, { requestId: s.request.id }));
        }),
        // A superseded request's prepared elements are kept alive.
        KeepsSupersededPending: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'selectTracks') return out;
          for (const [k, inst] of Object.entries(s.instances)) {
            if (inst.role === 'pending' && !out.state.instances[k]) {
              out.state.instances[k] = JSON.parse(JSON.stringify(inst));
              out.commands = out.commands.filter((c) => !(c.type === 'dispose' && c.key === k));
            }
          }
          return out;
        }),
        // The remembered active selection survives rollback, source changes and clears.
        StickyActiveSelection: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (s.activeSelection && !out.state.activeSelection) out.state.activeSelection = Object.assign({}, s.activeSelection);
          return out;
        }),
        // A failed pending request also takes the active set down.
        PendingFailureRollsBackActive: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (!out.commands.some((c) => c.type === 'report' && c.kind === 'requestFailed')) return out;
          for (const [k, inst] of Object.entries(out.state.instances)) {
            if (inst.role === 'active') { delete out.state.instances[k]; out.commands.push({ type: 'dispose', key: k }); }
          }
          out.state.mode = 'direct';
          return out;
        }),
        // A stale preparation failure is reported as the current request's.
        ReportsStaleFailure: withReduce((s, e) => {
          if (e.type !== 'prepareFailed' || !s.request) return Real.reduce(s, e);
          return Real.reduce(s, Object.assign({}, e, { requestId: s.request.id }));
        }),
        // Pending instances are not re-aligned after a video seek.
        PendingIgnoresSeek: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'videoSeeked') return out;
          for (const [k, inst] of Object.entries(out.state.instances)) {
            if (inst.role === 'pending') {
              inst.alignment = null;
              out.commands = out.commands.filter((c) => c.key !== k);
            }
          }
          return out;
        }),
        // A rollback leaves the current request alive (it can promote behind the revert).
        RollbackKeepsRequest: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (!out.commands.some((c) => c.type === 'report' && c.kind === 'rollback') || !s.request) return out;
          out.state.request = JSON.parse(JSON.stringify(s.request));
          for (const k of s.request.keys) {
            if (s.instances[k] && !out.state.instances[k]) out.state.instances[k] = JSON.parse(JSON.stringify(s.instances[k]));
          }
          out.commands = out.commands.filter((c) => !(c.type === 'dispose' && s.request.keys.includes(c.key)));
          return out;
        }),
        // An aligned sidecar that ran out just ahead of the playhead is played directly.
        PlaysEndedElement: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if ((e.type !== 'driftTick' && e.type !== 'snapshot' && e.type !== 'videoPlay') || !e.sidecars) return out;
          for (const [k, v] of Object.entries(e.sidecars)) {
            const inst = s.instances[k];
            if (inst && inst.role === 'active' && !inst.alignment && v.ended && out.state.transport.playing) {
              out.state.instances[k].alignment = null;
              out.commands = out.commands.filter((c) => c.key !== k);
              out.commands.push({ type: 'play', key: k, playId: 99 });
            }
          }
          return out;
        }),
        // A rate change does not re-plan an outstanding claim.
        RateNoReplan: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'videoRate') return out;
          for (const [k, inst] of Object.entries(out.state.instances)) {
            const before = s.instances[k] && s.instances[k].alignment;
            if (before && inst.alignment) inst.alignment = Object.assign({}, before);
          }
          out.commands = out.commands.filter((c) => c.type !== 'seek');
          return out;
        }),
        // A transport change keeps the stale claim (its kind and tolerance) instead of re-planning.
        KeepsStaleClaim: withReduce((s, e) => {
          const out = Real.reduce(s, e);
          if (e.type !== 'videoPause' && e.type !== 'videoPlay') return out;
          for (const [k, inst] of Object.entries(out.state.instances)) {
            const before = s.instances[k] && s.instances[k].alignment;
            if (before && inst.alignment && before.phase !== 'held') inst.alignment = Object.assign({}, before);
          }
          out.commands = out.commands.filter((c) => c.type !== 'seek');
          return out;
        }),
      };
    })();

    globalThis.AudioProps = (() => {
      const fold = (I, events, s0) => {
        let s = s0 || I.create();
        const commands = [];
        for (const e of events) {
          const out = I.reduce(s, e);
          s = out.state;
          commands.push(...out.commands);
        }
        return { s, commands };
      };
      const activeA1 = (I) => fold(I, [
        { type: 'register', key: 'a1', trackId: 'output', path: 'p/a1.m4a' },
        { type: 'promote', keys: ['a1'] },
      ]).s;

      // Slice 0 changes no behavior: the output map reproduces today's decision for
      // the video and the active set, and a pending instance is always muted.
      const outputMatchesLegacyDecision = (I) => {
        const bad = [];
        for (const mode of ['direct', 'muted', 'sidecars']) {
          for (const userMuted of [false, true]) {
            for (const volume of [0, 0.4, 1, 1.5, NaN]) {
              const { s } = fold(I, [
                { type: 'register', key: 'p1', trackId: 'mic', path: 'p/p1.m4a' },
                { type: 'setOutput', mode, userMuted, volume },
              ], activeA1(I));
              const d = PlayerCore.reviewAudioOutputDecision(mode, userMuted, volume);
              const m = I.map(s);
              const tag = mode + '/' + userMuted + '/' + volume;
              if (m.video.muted !== d.videoMuted) bad.push('video muted ' + tag);
              if (m.video.volume !== d.volume) bad.push('video volume ' + tag);
              if (!m.sidecars.a1 || m.sidecars.a1.muted !== d.sidecarMuted) bad.push('active muted ' + tag);
              if (!m.sidecars.p1 || m.sidecars.p1.muted !== true) bad.push('pending audible ' + tag);
            }
          }
        }
        return bad;
      };

      // Promotion is atomic: the new set becomes active and the old one is removed
      // and disposed in the same transition, so two sets can never both be audible.
      const promotionIsAtomic = (I) => {
        const bad = [];
        const start = fold(I, [
          { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 },
          { type: 'register', key: 'a2', trackId: 'output', path: 'p/a2.m4a' },
        ], activeA1(I)).s;
        const out = I.reduce(start, { type: 'promote', keys: ['a2'] });
        const m = I.map(out.state);
        if (!out.state.instances.a2 || out.state.instances.a2.role !== 'active') bad.push('new set not active');
        if (out.state.instances.a1) bad.push('old set still registered');
        if (m.sidecars.a1) bad.push('old set still in the output map');
        if (out.commands.filter((c) => c.type === 'dispose' && c.key === 'a1').length !== 1) bad.push('old set not disposed exactly once');
        if (!m.sidecars.a2 || m.sidecars.a2.muted !== false) bad.push('new set not audible in sidecars mode');
        if (out.state.mode !== 'sidecars') bad.push('promotion did not enter sidecars mode');
        const unknown = I.reduce(start, { type: 'promote', keys: ['zz'] });
        if (JSON.stringify(unknown.state) !== JSON.stringify(start)) bad.push('promoting an unknown key changed state');
        if (!unknown.commands.some((c) => c.type === 'report')) bad.push('promoting an unknown key was not reported');
        return bad;
      };

      // Leaving sidecars mode disposes the active set (as today) and keeps a pending
      // set registered and muted for its own request flow to finish or discard.
      const clearingSidecarsDisposesTheActiveSet = (I) => {
        const bad = [];
        const start = fold(I, [
          { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 },
          { type: 'register', key: 'p1', trackId: 'mic', path: 'p/p1.m4a' },
        ], activeA1(I)).s;
        for (const mode of ['direct', 'muted']) {
          const out = I.reduce(start, { type: 'clearSidecars', mode });
          if (out.state.instances.a1) bad.push(mode + ': active set still registered');
          if (!out.commands.some((c) => c.type === 'dispose' && c.key === 'a1')) bad.push(mode + ': active set not disposed');
          if (out.state.mode !== mode) bad.push(mode + ': mode not applied');
          if (!out.state.instances.p1 || out.state.instances.p1.role !== 'pending') bad.push(mode + ': pending set dropped');
          if (Object.values(I.map(out.state).sidecars).some((o) => o.muted === false)) bad.push(mode + ': a sidecar is audible');
        }
        return bad;
      };

      // Keys are opaque and unique: a duplicate registration is rejected and
      // reported, and discarding an unknown key is a no-op.
      const registrationRejectsDuplicates = (I) => {
        const bad = [];
        const start = activeA1(I);
        const dup = I.reduce(start, { type: 'register', key: 'a1', trackId: 'mic', path: 'p/x.m4a' });
        if (JSON.stringify(dup.state) !== JSON.stringify(start)) bad.push('duplicate registration changed state');
        if (!dup.commands.some((c) => c.type === 'report')) bad.push('duplicate registration not reported');
        const gone = I.reduce(start, { type: 'discard', keys: ['zz'] });
        if (JSON.stringify(gone.state) !== JSON.stringify(start) || gone.commands.length) bad.push('discarding an unknown key was not a no-op');
        const p = fold(I, [{ type: 'register', key: 'p1', trackId: 'mic', path: 'p/p1.m4a' }], start).s;
        const d = I.reduce(p, { type: 'discard', keys: ['p1', 'p1'] });
        if (d.state.instances.p1) bad.push('discard did not remove the instance');
        if (d.commands.filter((c) => c.type === 'dispose' && c.key === 'p1').length !== 1) bad.push('discard did not dispose the element exactly once');
        const activeDiscard = I.reduce(p, { type: 'discard', keys: ['a1'] });
        if (!activeDiscard.state.instances.a1 || activeDiscard.commands.length) bad.push('discard touched the active set');
        const two = fold(I, [{ type: 'register', key: 'p2', trackId: 'output', path: 'p/p2.m4a' }], p).s;
        const promoted = I.reduce(two, { type: 'promote', keys: ['p1', 'p2'] }).state;
        if (!['p1', 'p2'].every((k) => promoted.instances[k] && promoted.instances[k].role === 'active')) bad.push('multi-key promote did not activate every key');
        const again = I.reduce(promoted, { type: 'promote', keys: ['p1'] });
        if (JSON.stringify(again.state) !== JSON.stringify(promoted)) bad.push('promoting an already-active key changed state');
        return bad;
      };

      // The audit records both directions with exact context. An audit of mutes
      // only would satisfy later invariants while being useless as a gate.
      const auditRecordsBothDirections = (I) => {
        const bad = [];
        const s0 = fold(I, [{ type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 }], activeA1(I)).s;
        const muteEvent = { type: 'setOutput', mode: 'sidecars', userMuted: true, volume: 1 };
        const s1 = I.reduce(s0, muteEvent).state;
        const muted = I.audit(I.map(s0), I.map(s1), { reason: 'setOutput', state: s1 });
        const m = muted.find((e) => e.key === 'a1');
        if (!m) bad.push('mute not recorded');
        else if (m.from !== false || m.to !== true || m.reason !== 'setOutput' || m.mode !== 'sidecars' || m.role !== 'active') bad.push('mute recorded with wrong context ' + JSON.stringify(m));
        const s2 = I.reduce(s1, { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 }).state;
        const unmuted = I.audit(I.map(s1), I.map(s2), { reason: 'setOutput', state: s2 });
        const u = unmuted.find((e) => e.key === 'a1');
        if (!u) bad.push('unmute not recorded');
        else if (u.from !== true || u.to !== false || u.role !== 'active') bad.push('unmute recorded with wrong context ' + JSON.stringify(u));
        const s3 = I.reduce(s2, { type: 'clearSidecars', mode: 'direct' }).state;
        const video = I.audit(I.map(s2), I.map(s3), { reason: 'clearSidecars', state: s3 }).find((e) => e.key === 'video');
        if (!video || video.from !== true || video.to !== false || video.mode !== 'direct') bad.push('video unmute not recorded with context');
        if (I.audit(I.map(s2), I.map(s2), { reason: 'noop', state: s2 }).length) bad.push('audit recorded a non-change');
        // Slice 1 context: a claim-induced mute records the claim and the video seek.
        const r = fold(I, [{ type: 'instanceReady', key: 'a1', duration: 60 }], s0).s;
        const seeking = I.reduce(r, { type: 'videoSeekStart', target: 5, video: { playheadTime: 0, seeking: false, paused: true, rate: 1, readyState: 4 }, sidecars: {} }).state;
        const claimed = I.audit(I.map(r), I.map(seeking), { reason: 'videoSeekStart', state: seeking }).find((e) => e.key === 'a1');
        if (!claimed || claimed.to !== true || claimed.outstanding !== true || claimed.videoSeeking !== true) bad.push('claim-induced mute recorded without outstanding/videoSeeking ' + JSON.stringify(claimed));
        return bad;
      };

      // --- Slice 1: the seek gate and claims ---
      // Live samples, as the executor attaches them to every event at apply time.
      const V = (playheadTime, o) => Object.assign({ playheadTime, seeking: false, paused: true, rate: 1, readyState: 4 }, o || {});
      const S = (currentTime, o) => Object.assign({ seeking: false, paused: true, currentTime, ended: false, duration: 60, readyState: 4 }, o || {});
      const at = (type, video, sidecars, extra) => Object.assign({ type, video, sidecars }, extra || {});
      const audible = (I, s, k) => { const o = I.map(s).sidecars[k]; return Boolean(o) && o.muted === false; };
      const cmds = (out, type, k) => out.commands.filter((c) => c.type === type && (k === undefined || c.key === k));
      // An active, ready, audible a1 (60 s track) in sidecars mode; playing if asked.
      const readyA1 = (I, playing) => {
        const events = [
          { type: 'register', key: 'a1', trackId: 'output', path: 'p/a1.m4a' },
          { type: 'instanceReady', key: 'a1', duration: 60 },
          { type: 'promote', keys: ['a1'] },
          { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 },
        ];
        if (playing) events.push(at('videoPlay', V(10, { paused: false }), { a1: S(10, { paused: false }) }));
        return fold(I, events).s;
      };

      // A paused scrub: muted from videoSeekStart, still muted after videoSeeked issues
      // the seek, and audible only on a later sample that shows the seek landed.
      const seekGateMutesUntilEvidence = (I) => {
        const bad = [];
        let s = readyA1(I, false);
        if (!audible(I, s, 'a1')) bad.push('setup: a1 not audible');
        let out = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10) }, { target: 30 }));
        s = out.state;
        if (audible(I, s, 'a1')) bad.push('audible after videoSeekStart');
        if (!cmds(out, 'pause', 'a1').length) bad.push('videoSeekStart did not pause a1');
        out = I.reduce(s, at('videoSeeked', V(30), { a1: S(10) }));
        s = out.state;
        const seek = cmds(out, 'seek', 'a1')[0];
        if (!seek || seek.time !== 30) bad.push('videoSeeked did not seek a1 to the playhead');
        if (audible(I, s, 'a1')) bad.push('audible right after videoSeeked, before the sidecar seek landed');
        s = I.reduce(s, at('snapshot', V(30), { a1: S(10, { seeking: true }) }, { key: 'a1' })).state;
        if (audible(I, s, 'a1')) bad.push('audible while the sidecar is seeking');
        s = I.reduce(s, at('snapshot', V(30), { a1: S(30) }, { key: 'a1' })).state;
        if (!audible(I, s, 'a1')) bad.push('not audible after the seek landed on the playhead');
        return bad;
      };

      // A playing scrub: the interim rule clears only when the sidecar is not seeking
      // and within 0.5 s, and the sidecar is played again with the video.
      const playingScrubNeedsLandedSeek = (I) => {
        const bad = [];
        let s = readyA1(I, true);
        s = I.reduce(s, at('videoSeekStart', V(10, { paused: false }), { a1: S(10, { paused: false }) }, { target: 40 })).state;
        const out = I.reduce(s, at('videoSeeked', V(40, { paused: false }), { a1: S(10, { paused: true }) }));
        s = out.state;
        const order = out.commands.filter((c) => c.key === 'a1').map((c) => c.type).join(',');
        if (!/seek.*play/.test(order)) bad.push('playing scrub did not seek then play a1: ' + order);
        s = I.reduce(s, at('snapshot', V(40.1, { paused: false }), { a1: S(40.09, { seeking: true, paused: false }) }, { key: 'a1' })).state;
        if (audible(I, s, 'a1')) bad.push('audible while its seek is still in flight');
        s = I.reduce(s, at('snapshot', V(40.2, { paused: false }), { a1: S(40.215, { paused: false }) }, { key: 'a1' })).state;
        if (!audible(I, s, 'a1')) bad.push('not audible once landed within the playing tolerance');
        return bad;
      };

      // Volume and user mute changes cannot unmute an element mid-seek or mid-claim.
      const outputChangesCannotUnmuteAClaim = (I) => {
        const bad = [];
        let s = readyA1(I, false);
        s = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10) }, { target: 20 })).state;
        for (const [label, e] of [
          ['volume', { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 0.6 }],
          ['unmute', { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 }],
        ]) {
          if (audible(I, I.reduce(s, e).state, 'a1')) bad.push(label + ' during the video seek made a1 audible');
        }
        s = I.reduce(s, at('videoSeeked', V(20), { a1: S(10) })).state;
        const v = I.reduce(s, { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 0.6 }).state;
        if (audible(I, v, 'a1')) bad.push('volume change with an outstanding claim made a1 audible');
        return bad;
      };

      // Clearing needs evidence taken after the claim, and the paused deadband is
      // inclusive: 0.025 s clears, more does not.
      const clearingNeedsPostClaimEvidence = (I) => {
        const bad = [];
        let s = readyA1(I, false);
        s = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10) }, { target: 20 })).state;
        // The pre-claim sample already sits on the target: it must not clear the claim.
        const pre = I.reduce(s, at('videoSeeked', V(20), { a1: S(20) })).state;
        if (audible(I, pre, 'a1')) bad.push('cleared by a sample taken in the claim transition');
        const edge = I.reduce(pre, at('snapshot', V(20), { a1: S(20.025) }, { key: 'a1' })).state;
        if (!audible(I, edge, 'a1')) bad.push('0.025 s did not clear (deadband must be inclusive)');
        const over = I.reduce(pre, at('snapshot', V(20), { a1: S(20.0255) }, { key: 'a1' })).state;
        if (audible(I, over, 'a1')) bad.push('0.0255 s cleared (outside the deadband)');
        const notReady = I.reduce(pre, at('snapshot', V(20), { a1: S(20, { readyState: 1 }) }, { key: 'a1' })).state;
        if (audible(I, notReady, 'a1')) bad.push('cleared from a sidecar without current data');
        const videoSeeking = I.reduce(pre, at('snapshot', V(20, { seeking: true }), { a1: S(20) }, { key: 'a1' })).state;
        if (audible(I, videoSeeking, 'a1')) bad.push('cleared while the video is seeking');
        return bad;
      };

      // A missed `seeked` is recovered from a sample with the video not seeking: the
      // gate closes and claims start, but that same sample cannot clear them.
      const missedSeekedRecoversWithoutClearing = (I) => {
        const bad = [];
        let s = readyA1(I, false);
        s = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10) }, { target: 20 })).state;
        const out = I.reduce(s, at('snapshot', V(20), { a1: S(20) }, { key: 'a1' }));
        if (out.state.transport.videoSeeking) bad.push('a sample with the video not seeking did not close the gate');
        if (!cmds(out, 'seek', 'a1').length) bad.push('recovery did not start the claim (no seek)');
        if (audible(I, out.state, 'a1')) bad.push('recovery cleared the claim from its own sample');
        const later = I.reduce(out.state, at('snapshot', V(20), { a1: S(20) }, { key: 'a1' })).state;
        if (!audible(I, later, 'a1')) bad.push('a later landed sample did not clear the recovered claim');
        // videoSeekStart's own sample is pre-assignment (video not yet seeking) and is not a recovery.
        const start = I.reduce(readyA1(I, false), at('videoSeekStart', V(10), { a1: S(10) }, { target: 20 })).state;
        if (!start.transport.videoSeeking) bad.push('videoSeekStart treated its own pre-assignment sample as a recovery');
        return bad;
      };

      // Transport follow plays aligned tracks with the video, never an exhausted one.
      const transportNeverPlaysAnExhaustedTrack = (I) => {
        const bad = [];
        let s = fold(I, [
          { type: 'register', key: 'b1', trackId: 'mic', path: 'p/b1.m4a' },
          { type: 'instanceReady', key: 'b1', duration: 5 },
          { type: 'register', key: 'a2', trackId: 'output', path: 'p/a2.m4a' },
          { type: 'instanceReady', key: 'a2', duration: 60 },
        ], readyA1(I, false)).s;
        s = I.reduce(s, { type: 'promote', keys: ['a2', 'b1'] }).state;
        const ended = S(5, { ended: true, duration: 5 });
        const out = I.reduce(s, at('videoPlay', V(30, { paused: false }), { a2: S(30), b1: ended }));
        if (!cmds(out, 'play', 'a2').length) bad.push('aligned a2 did not start with the video');
        if (cmds(out, 'play', 'b1').length) bad.push('exhausted b1 was played (restarts it from 0)');
        const t = I.reduce(out.state, at('videoSeekStart', V(30, { paused: false }), { a2: S(30), b1: ended }, { target: 45 })).state;
        const seeked = I.reduce(t, at('videoSeeked', V(45, { paused: false }), { a2: S(30), b1: ended }));
        if (cmds(seeked, 'play', 'b1').length) bad.push('exhausted b1 was played after a seek past its end');
        const settled = I.reduce(seeked.state, at('snapshot', V(45.1, { paused: false }), { a2: S(45.05, { paused: false }), b1: ended }, { key: 'b1' })).state;
        if (settled.instances.b1.alignment) bad.push('an exhausted track never clears its claim');
        return bad;
      };

      // Drift corrections claim (mute) the element before seeking it, and only past
      // the 0.10 s drift trigger while playing (hysteresis over the 0.04 s clear).
      const driftCorrectionsClaim = (I) => {
        const bad = [];
        const s = readyA1(I, true);
        const over = I.reduce(s, at('driftTick', V(16, { paused: false }), { a1: S(16.125, { paused: false }) }));
        if (!cmds(over, 'seek', 'a1').length) bad.push('0.125 s drift was not corrected');
        if (audible(I, over.state, 'a1')) bad.push('drift correction seeks an audible element');
        const edge = I.reduce(s, at('driftTick', V(16, { paused: false }), { a1: S(16.09375, { paused: false }) }));
        if (cmds(edge, 'seek', 'a1').length || !audible(I, edge.state, 'a1')) bad.push('0.094 s drift was corrected (inside the drift trigger)');
        const paused = readyA1(I, false);
        const pd = I.reduce(paused, at('snapshot', V(20), { a1: S(20.05) }, { key: 'a1' }));
        if (!cmds(pd, 'seek', 'a1').length || audible(I, pd.state, 'a1')) bad.push('paused drift past the deadband was not claimed');
        return bad;
      };

      // A claim that keeps missing retries a bounded number of times, then rolls the
      // active set back to direct (reported once); nothing but evidence clears it.
      const exhaustedRetriesStayMuted = (I) => {
        const bad = [];
        let s = readyA1(I, false);
        s = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10) }, { target: 20 })).state;
        s = I.reduce(s, at('videoSeeked', V(20), { a1: S(10) })).state;
        let seeks = 0;
        let reports = 0;
        for (let i = 0; i < 12; i++) {
          const out = I.reduce(s, at('snapshot', V(20), { a1: S(19) }, { key: 'a1' }));
          seeks += cmds(out, 'seek', 'a1').length;
          reports += out.commands.filter((c) => c.type === 'report' && c.kind === 'rollback').length;
          s = out.state;
          if (audible(I, s, 'a1')) { bad.push('audible after ' + (i + 1) + ' misses'); break; }
        }
        if (seeks === 0 || seeks > 6) bad.push('retries not bounded: ' + seeks + ' seeks');
        if (reports !== 1) bad.push('rollback reported ' + reports + ' times');
        if (s.instances.a1) bad.push('the active set was not rolled back');
        if (s.mode !== 'direct') bad.push('rollback did not return to direct playback');
        return bad;
      };

      // A transport change re-plans an outstanding claim for the new transport: a
      // playing claim becomes a paused one (re-seeked, with the paused deadband).
      const transportChangeReplansClaims = (I) => {
        const bad = [];
        let s = readyA1(I, true);
        s = I.reduce(s, at('videoSeekStart', V(10, { paused: false }), { a1: S(10, { paused: false }) }, { target: 30 })).state;
        s = I.reduce(s, at('videoSeeked', V(30, { paused: false }), { a1: S(10) })).state;
        const claim = s.instances.a1.alignment;
        const out = I.reduce(s, at('videoPause', V(30.2), { a1: S(30.05, { paused: false }) }));
        const next = out.state.instances.a1.alignment;
        if (!claim || !next || next.claimId === claim.claimId || next.kind !== 'paused') bad.push('pause did not re-plan the claim as paused');
        if (!cmds(out, 'pause', 'a1').length || !cmds(out, 'seek', 'a1').length) bad.push('re-plan did not pause and re-seek a1');
        const loose = I.reduce(out.state, at('snapshot', V(30.2), { a1: S(30.0) }, { key: 'a1' })).state;
        if (audible(I, loose, 'a1')) bad.push('paused claim cleared 0.2 s off (kept the playing tolerance)');
        if (next) {
          const dup = I.reduce(out.state, at('videoPause', V(30.2), { a1: S(30.0) }));
          const after = dup.state.instances.a1.alignment;
          if (!after || after.claimId !== next.claimId) bad.push('a duplicate pause re-planned (no-op transport changes must not starve claims)');
        }
        return bad;
      };

      // Only the claimed sidecar's own observation or a drift tick counts as a miss:
      // a volume drag or another sidecar's snapshot never burns retries.
      const unrelatedEventsDoNotRetry = (I) => {
        const bad = [];
        let s = fold(I, [
          { type: 'register', key: 'a2', trackId: 'mic', path: 'p/a2.m4a' },
          { type: 'instanceReady', key: 'a2', duration: 60 },
        ], readyA1(I, false)).s;
        s = I.reduce(s, { type: 'promote', keys: ['a1', 'a2'] }).state;
        s = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10), a2: S(10) }, { target: 20 })).state;
        s = I.reduce(s, at('videoSeeked', V(20), { a1: S(10), a2: S(10) })).state;
        let seeks = 0;
        for (let i = 0; i < 8; i++) {
          const out = I.reduce(s, at('setOutput', V(20), { a1: S(19), a2: S(20) }, { mode: 'sidecars', userMuted: false, volume: 0.5 + i / 20 }));
          seeks += cmds(out, 'seek', 'a1').length;
          s = out.state;
          const other = I.reduce(s, at('snapshot', V(20), { a1: S(19), a2: S(20) }, { key: 'a2' }));
          seeks += cmds(other, 'seek', 'a1').length;
          s = other.state;
        }
        if (seeks) bad.push(seeks + ' retry seeks from unrelated events');
        if (!s.instances.a1 || !s.instances.a1.alignment || s.instances.a1.alignment.retries !== 0) {
          bad.push('unrelated events counted as retries');
          return bad;
        }
        const own = I.reduce(s, at('snapshot', V(20), { a1: S(19), a2: S(20) }, { key: 'a1' }));
        if (cmds(own, 'seek', 'a1').length !== 1) bad.push("a1's own miss did not retry");
        return bad;
      };

      // play() on an ended video seeks to 0 with no JS assignment, and its `play` can be
      // handled before its `seeking`: the sampled seek enters the gate first.
      const unseenVideoSeekEntersTheGate = (I) => {
        const bad = [];
        const s = readyA1(I, false);
        const out = I.reduce(s, at('videoPlay', V(0, { seeking: true, paused: false }), { a1: S(60, { ended: true }) }));
        if (!out.state.transport.videoSeeking) bad.push('a sampled video seek did not enter the gate');
        if (audible(I, out.state, 'a1')) bad.push('a1 audible during an unseen video seek');
        if (cmds(out, 'play', 'a1').length) bad.push('a1 played against an unseen video seek');
        if (!out.state.transport.playing) bad.push('the play itself was lost');
        const seeked = I.reduce(out.state, at('videoSeeked', V(0, { paused: false }), { a1: S(60, { ended: true }) }));
        if (!cmds(seeked, 'seek', 'a1').length || !cmds(seeked, 'play', 'a1').length) bad.push('videoSeeked did not re-seek and play a1');
        return bad;
      };

      // An active element that is playable but whose `canplay` was missed is still
      // claimed by the seek gate.
      const playableSampleMakesAnInstanceReady = (I) => {
        const bad = [];
        const s = fold(I, [
          { type: 'register', key: 'a1', trackId: 'output', path: 'p/a1.m4a' },
          { type: 'promote', keys: ['a1'] },
          { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 },
        ]).s;
        const out = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10, { readyState: 4 }) }, { target: 20 }));
        if (!out.state.instances.a1.alignment) bad.push('a playable active element was not claimed');
        const seeked = I.reduce(out.state, at('videoSeeked', V(20), { a1: S(10) }));
        if (audible(I, seeked.state, 'a1') || !cmds(seeked, 'seek', 'a1').length) bad.push('a playable active element was not re-seeked under a claim');
        return bad;
      };

      // A source change disposes the old active set; it never unmutes a claimed
      // (possibly still seeking) sidecar by dropping its claim.
      const sourceChangeNeverUnmutesAClaim = (I) => {
        const bad = [];
        let s = readyA1(I, false);
        s = I.reduce(s, at('videoSeekStart', V(10), { a1: S(10) }, { target: 20 })).state;
        s = I.reduce(s, at('videoSeeked', V(20), { a1: S(10) })).state;
        const out = I.reduce(s, at('sourceChanged', V(20), { a1: S(14, { seeking: true }) }));
        if (audible(I, out.state, 'a1')) bad.push('sourceChanged unmuted a claimed sidecar');
        if (out.state.instances.a1) bad.push('the old active set survived the source change');
        if (!cmds(out, 'dispose', 'a1').length) bad.push('the old active set was not disposed');
        if (out.state.transport.videoSeeking) bad.push('sourceChanged left the gate set');
        return bad;
      };

      // A track shorter than the playhead that stopped within the deadband of its end
      // without reporting `ended` is exhausted, not a failed seek.
      const clampedEndClearsAsExhausted = (I) => {
        const bad = [];
        let s = fold(I, [
          { type: 'register', key: 'b1', trackId: 'mic', path: 'p/b1.m4a' },
          { type: 'instanceReady', key: 'b1', duration: 5 },
          { type: 'promote', keys: ['b1'] },
          { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 },
        ]).s;
        s = I.reduce(s, at('videoSeekStart', V(2), { b1: S(2, { duration: 5 }) }, { target: 30 })).state;
        s = I.reduce(s, at('videoSeeked', V(30), { b1: S(2, { duration: 5 }) })).state;
        const out = I.reduce(s, at('snapshot', V(30), { b1: S(4.996, { duration: 5 }) }, { key: 'b1' }));
        if (out.state.instances.b1.alignment) bad.push('a track clamped at its end did not clear as exhausted');
        if (cmds(out, 'seek', 'b1').length) bad.push('a track clamped at its end was re-seeked');
        const short = I.reduce(s, at('snapshot', V(30), { b1: S(4.9, { duration: 5 }) }, { key: 'b1' }));
        if (!short.state.instances.b1.alignment) bad.push('a track 0.1 s short of its end cleared as exhausted');
        return bad;
      };

      // --- Slice 2: flying seek, adaptive lead, end zone, stalls, play rejection ---
      // Two ready active tracks, playing at `rate`, scrubbed to `to`; returns the state
      // right after videoSeeked and its transition.
      const playingScrub = (I, to, rate, extra) => {
        let s = fold(I, [
          { type: 'register', key: 'a1', trackId: 'output', path: 'p/a1.m4a' },
          { type: 'instanceReady', key: 'a1', duration: 60 },
          { type: 'register', key: 'a2', trackId: 'mic', path: 'p/a2.m4a' },
          { type: 'instanceReady', key: 'a2', duration: 60 },
          { type: 'promote', keys: ['a1', 'a2'] },
          { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 },
          at('videoPlay', V(10, { paused: false }), { a1: S(10, { paused: false }), a2: S(10, { paused: false }) }),
        ]).s;
        if (rate && rate !== 1) s = I.reduce(s, at('videoRate', V(10, Object.assign({ paused: false, rate }, extra)), { a1: S(10, { paused: false }), a2: S(10, { paused: false }) }, { rate })).state;
        s = I.reduce(s, at('videoSeekStart', V(10, { paused: false, rate: rate || 1 }), { a1: S(10, { paused: false }), a2: S(10, { paused: false }) }, { target: to })).state;
        const out = I.reduce(s, at('videoSeeked', V(to, Object.assign({ paused: false, rate: rate || 1 }, extra)), { a1: S(10), a2: S(10) }));
        return out;
      };
      const seekTime = (out, k) => { const c = cmds(out, 'seek', k)[0]; return c ? c.time : null; };
      const near = (a, b) => a !== null && Math.abs(a - b) < 1e-9;

      // A playing claim seeks ahead of the playhead by the instance's lead (scaled
      // by the rate), and clears at 0.04 s only with the sidecar running.
      const flyingSeekLeadsThePlayhead = (I) => {
        const bad = [];
        const out = playingScrub(I, 16, 1);
        if (!near(seekTime(out, 'a1'), 16.015)) bad.push('rate 1 seek target ' + seekTime(out, 'a1') + ', expected 16.015');
        const fast = playingScrub(I, 16, 2);
        if (!near(seekTime(fast, 'a1'), 16.03)) bad.push('rate 2 seek target ' + seekTime(fast, 'a1') + ', expected 16.03');
        return bad;
      };

      const playingClearToleranceIsTight = (I) => {
        const bad = [];
        const s = playingScrub(I, 16, 1).state;
        const ok = I.reduce(s, at('snapshot', V(16, { paused: false }), { a1: S(16.0390625, { paused: false }), a2: S(16, { paused: false }) }, { key: 'a1' })).state;
        if (!audible(I, ok, 'a1')) bad.push('0.039 s error did not clear');
        const over = I.reduce(s, at('snapshot', V(16, { paused: false }), { a1: S(16.0400390625, { paused: false }), a2: S(16, { paused: false }) }, { key: 'a1' })).state;
        if (audible(I, over, 'a1')) bad.push('0.04004 s error cleared (outside the tolerance)');
        const paused = I.reduce(s, at('snapshot', V(16, { paused: false }), { a1: S(16, { paused: true }), a2: S(16, { paused: false }) }, { key: 'a1' })).state;
        if (audible(I, paused, 'a1')) bad.push('a playing claim cleared on a still-paused sidecar');
        return bad;
      };

      // Each instance learns its own lead from where its seek landed, with a capped
      // step, and the next claim uses it.
      const leadAdaptsPerInstance = (I) => {
        const bad = [];
        let s = playingScrub(I, 16, 1).state;
        s = I.reduce(s, at('snapshot', V(16, { paused: false }), { a1: S(15.987, { paused: false }), a2: S(15.9985, { paused: false }) }, { key: 'a1' })).state;
        const l1 = s.instances.a1.seekLead;
        const l2 = s.instances.a2.seekLead;
        if (!(Math.abs(l1 - (0.015 + 0.35 * 0.013)) < 1e-9)) bad.push('a1 lead ' + l1 + ', expected ' + (0.015 + 0.35 * 0.013));
        if (!(Math.abs(l2 - (0.015 + 0.35 * 0.0015)) < 1e-9)) bad.push('a2 lead ' + l2 + ', expected ' + (0.015 + 0.35 * 0.0015));
        if (!audible(I, s, 'a1') || !audible(I, s, 'a2')) bad.push('both landed within tolerance but did not clear');
        // A later drift claim seeks with the learned lead.
        const drift = I.reduce(s, at('driftTick', V(30, { paused: false }), { a1: S(30.5, { paused: false }), a2: S(30, { paused: false }) }));
        if (!near(seekTime(drift, 'a1'), 30 + l1)) bad.push('drift claim did not use a1 learned lead');
        // A non-finite sample never poisons the lead.
        const nan = I.reduce(playingScrub(I, 16, 1).state, at('snapshot', V(16, { paused: false }), { a1: S(NaN, { paused: false }), a2: S(16, { paused: false }) }, { key: 'a1' })).state;
        if (!nan.instances.a1 || !Number.isFinite(nan.instances.a1.seekLead)) bad.push('a NaN sample made the lead non-finite');
        // One huge miss moves the lead by at most alpha * 0.08 s.
        let t = playingScrub(I, 16, 1).state;
        t = I.reduce(t, at('snapshot', V(16, { paused: false }), { a1: S(15.7, { paused: false }), a2: S(16, { paused: false }) }, { key: 'a1' })).state;
        if (t.instances.a1 && t.instances.a1.seekLead > 0.015 + 0.35 * 0.08 + 1e-9) bad.push('a 0.3 s miss moved the lead past the step cap: ' + t.instances.a1.seekLead);
        return bad;
      };

      // Near the end there is no room to seek: the claim waits muted in the end zone
      // (no clamped seek), and ends when the track is exhausted or a pause re-plans it.
      const endZoneWaitsInsteadOfClamping = (I) => {
        const bad = [];
        const out = playingScrub(I, 29.97, 1, { duration: 30 });
        const a = out.state.instances.a1.alignment;
        if (!a || a.phase !== 'endzone') bad.push('no end zone 30 ms before the video end');
        if (cmds(out, 'seek', 'a1').length) bad.push('end zone issued a clamped seek');
        if (audible(I, out.state, 'a1')) bad.push('audible in the end zone');
        const paused = I.reduce(out.state, at('videoPause', V(30, { duration: 30 }), { a1: S(10), a2: S(10) }));
        const p = paused.state.instances.a1.alignment;
        if (!p || p.kind !== 'paused' || !cmds(paused, 'seek', 'a1').length) bad.push('the video end did not re-plan the end zone as a paused claim');
        const trim = playingScrub(I, 19.97, 1, { duration: 30, trimEnd: 20 });
        if (!trim.state.instances.a1.alignment || trim.state.instances.a1.alignment.phase !== 'endzone') bad.push('no end zone before the trim end');
        // A track shorter than the video: the end zone ends once the playhead passes it.
        let b = fold(I, [
          { type: 'register', key: 'b1', trackId: 'mic', path: 'p/b1.m4a' },
          { type: 'instanceReady', key: 'b1', duration: 10 },
        ], readyA1(I, true)).s;
        b = I.reduce(b, { type: 'promote', keys: ['b1'] }).state;
        b = I.reduce(b, at('videoSeekStart', V(5, { paused: false }), { b1: S(5, { duration: 10 }) }, { target: 9.97 })).state;
        b = I.reduce(b, at('videoSeeked', V(9.97, { paused: false }), { b1: S(5, { duration: 10 }) })).state;
        if (!b.instances.b1.alignment || b.instances.b1.alignment.phase !== 'endzone') bad.push('no end zone before a shorter track ends');
        b = I.reduce(b, at('driftTick', V(10.2, { paused: false }), { b1: S(9.9, { duration: 10, paused: true }) })).state;
        if (b.instances.b1.alignment) bad.push('the end zone did not end once the track was exhausted');
        return bad;
      };

      // Room opening up again (the trim end moved, or simple trim turned off) while
      // playing re-plans an end-zone claim instead of stranding it muted.
      const endZoneReopensWhenRoomReturns = (I) => {
        const bad = [];
        const s = playingScrub(I, 19.97, 1, { duration: 60, trimEnd: 20 }).state;
        if (!s.instances.a1.alignment || s.instances.a1.alignment.phase !== 'endzone') { bad.push('setup: no end zone'); return bad; }
        const still = I.reduce(s, at('driftTick', V(19.99, { paused: false, duration: 60, trimEnd: 20 }), { a1: S(19.9), a2: S(19.9) }));
        if (!still.state.instances.a1.alignment || still.state.instances.a1.alignment.phase !== 'endzone') bad.push('left the end zone with no room');
        const out = I.reduce(s, at('driftTick', V(20.1, { paused: false, duration: 60, trimEnd: null }), { a1: S(19.9), a2: S(19.9) }));
        const a = out.state.instances.a1.alignment;
        if (!a || a.phase !== 'seeking') bad.push('the end zone did not re-plan once the trim end was gone');
        if (!near(seekTime(out, 'a1'), 20.1 + 0.015)) bad.push('re-opened claim did not seek ahead of the playhead: ' + seekTime(out, 'a1'));
        if (!cmds(out, 'play', 'a1').length) bad.push('re-opened claim did not play the parked sidecar');
        // An exhausted track clears the end zone only once it is actually paused.
        let b = fold(I, [
          { type: 'register', key: 'b1', trackId: 'mic', path: 'p/b1.m4a' },
          { type: 'instanceReady', key: 'b1', duration: 10 },
        ], readyA1(I, true)).s;
        b = I.reduce(b, { type: 'promote', keys: ['b1'] }).state;
        b = I.reduce(b, at('videoSeekStart', V(5, { paused: false }), { b1: S(5, { duration: 10 }) }, { target: 9.97 })).state;
        b = I.reduce(b, at('videoSeeked', V(9.97, { paused: false }), { b1: S(5, { duration: 10 }) })).state;
        const running = I.reduce(b, at('driftTick', V(10.2, { paused: false }), { b1: S(9.9, { duration: 10, paused: false }) })).state;
        if (!running.instances.b1.alignment) bad.push('cleared the end zone of a track that was still running');
        return bad;
      };

      // A sidecar seek that never finishes is retried on a drift tick after the
      // stall timeout, never cleared.
      const stalledSeekRetries = (I) => {
        const bad = [];
        const s = playingScrub(I, 16, 1, { now: 1000 }).state;
        const early = I.reduce(s, at('driftTick', V(16.5, { paused: false, now: 1500 }), { a1: S(16, { seeking: true, paused: false }), a2: S(16.5, { paused: false }) }));
        if (cmds(early, 'seek', 'a1').length) bad.push('retried a seek after only 500 ms');
        const late = I.reduce(s, at('driftTick', V(17.2, { paused: false, now: 2200 }), { a1: S(16, { seeking: true, paused: false }), a2: S(17.2, { paused: false }) }));
        if (!cmds(late, 'seek', 'a1').length) bad.push('a seek stalled 1.2 s was not retried');
        if (audible(I, late.state, 'a1')) bad.push('a stalled seek became audible');
        return bad;
      };

      // play() rejections: only the latest play of an active instance counts, AbortError
      // is ignored, the first real rejection retries, the second rolls back.
      const playRejectionRetriesOnceThenRollsBack = (I) => {
        const bad = [];
        const out = playingScrub(I, 16, 1);
        let s = out.state;
        const play = cmds(out, 'play', 'a1')[0];
        if (!play || !play.playId) { bad.push('play commands carry no playId'); return bad; }
        const stale = I.reduce(s, at('playRejected', V(16, { paused: false }), {}, { key: 'a1', playId: play.playId - 1, errorName: 'NotAllowedError' }));
        if (JSON.stringify(stale.state) !== JSON.stringify(s)) bad.push('a stale rejection changed state');
        const abort = I.reduce(s, at('playRejected', V(16, { paused: false }), {}, { key: 'a1', playId: play.playId, errorName: 'AbortError' }));
        if (JSON.stringify(abort.state) !== JSON.stringify(s)) bad.push('an AbortError changed state');
        const pausedFirst = I.reduce(s, at('videoPause', V(16), { a1: S(16), a2: S(16) })).state;
        const late = I.reduce(pausedFirst, at('playRejected', V(16), { a1: S(16), a2: S(16) }, { key: 'a1', playId: pausedFirst.instances.a1.lastPlayId, errorName: 'NotAllowedError' }));
        if (late.state.instances.a1 && late.state.instances.a1.playRetried) bad.push('a rejection after a pause used up the retry');
        const first = I.reduce(s, at('playRejected', V(16, { paused: false }), { a1: S(16), a2: S(16, { paused: false }) }, { key: 'a1', playId: play.playId, errorName: 'NotAllowedError' }));
        const retry = cmds(first, 'play', 'a1')[0];
        if (!retry || retry.playId === play.playId) bad.push('the first rejection did not retry with a new play');
        if (!first.state.instances.a1 || audible(I, first.state, 'a1')) bad.push('the first rejection did not keep a1 claimed');
        // A user pause and play in between restores the retry.
        const cycled = I.reduce(I.reduce(first.state, at('videoPause', V(16), { a1: S(16), a2: S(16) })).state,
          at('videoPlay', V(16, { paused: false }), { a1: S(16), a2: S(16) })).state;
        if (cycled.instances.a1 && cycled.instances.a1.playRetried) bad.push('a user pause and play did not restore the play retry');
        const second = I.reduce(first.state, at('playRejected', V(16, { paused: false }), { a1: S(16), a2: S(16, { paused: false }) }, { key: 'a1', playId: retry ? retry.playId : 0, errorName: 'NotAllowedError' }));
        if (second.state.instances.a1 || second.state.mode !== 'direct') bad.push('the second rejection did not roll back');
        if (!second.commands.some((c) => c.type === 'report' && c.kind === 'rollback')) bad.push('rollback not reported');
        return bad;
      };

      // A rate change re-plans an outstanding claim for the new rate; during a video
      // seek it only updates the transport.
      const rateChangeReplans = (I) => {
        const bad = [];
        const s = playingScrub(I, 16, 1).state;
        const before = s.instances.a1.alignment.claimId;
        const out = I.reduce(s, at('videoRate', V(16.1, { paused: false, rate: 2 }), { a1: S(16.02, { paused: false }), a2: S(16.1, { paused: false }) }, { rate: 2 }));
        const a = out.state.instances.a1.alignment;
        if (!a || a.claimId === before) bad.push('rate change did not re-plan the claim');
        if (!near(seekTime(out, 'a1'), 16.1 + 0.015 * 2)) bad.push('re-planned seek ignored the new rate: ' + seekTime(out, 'a1'));
        let g = readyA1(I, true);
        g = I.reduce(g, at('videoSeekStart', V(10, { paused: false }), { a1: S(10, { paused: false }) }, { target: 20 })).state;
        const during = I.reduce(g, at('videoRate', V(20, { paused: false, rate: 2, seeking: true }), { a1: S(10) }, { rate: 2 }));
        if (cmds(during, 'seek').length || during.state.transport.rate !== 2) bad.push('rate change during a video seek did more than update the transport');
        return bad;
      };

      // --- Slice 3: requests, preparation and promotion ---
      const CLIP = 'c.mp4';
      const sel = (selectionKey, trackIds, kind, o) => Object.assign({ type: 'selectTracks', clipPath: CLIP, sourceGeneration: 1, trackIds, selectionKey, kind: kind || 'sidecars' }, o || {});
      const source = (I, s0) => fold(I, [
        { type: 'sourceChanged', clipPath: CLIP, sourceGeneration: 1 },
        { type: 'setOutput', userMuted: false, volume: 1 },
      ], s0).s;
      const files = (ids) => ids.map((id) => ({ trackId: id, path: 'p/' + id + '.m4a' }));
      const startCmd = (out) => out.commands.find((c) => c.type === 'startPrepare');
      const createdKeys = (out) => out.commands.filter((c) => c.type === 'create').map((c) => c.key);
      const reports = (out, kind) => out.commands.filter((c) => c.type === 'report' && c.kind === kind);
      // Selects `ids`, finishes their preparation and marks them ready (paused at
      // `ph`); returns the state and the pending keys.
      const prepared = (I, s0, key, ids, ph) => {
        let out = I.reduce(s0, sel(key, ids));
        const start = startCmd(out);
        out = I.reduce(out.state, at('prepareFinished', V(ph), {}, { requestId: start.requestId, files: files(ids) }));
        const keys = createdKeys(out);
        let st = out.state;
        for (const k of keys) {
          const samples = {};
          for (const q of keys) samples[q] = S(0);
          st = I.reduce(st, at('instanceReady', V(ph), samples, { key: k, duration: 60 })).state;
        }
        return { s: st, keys };
      };
      const samplesFor = (keys, f) => Object.fromEntries(keys.map((k) => [k, f(k)]));

      // D3: a switch promotes only once every prepared track has been aligned with
      // evidence, and then atomically (the old set keeps playing until the swap).
      const promotionWaitsForAlignedPendingSet = (I) => {
        const bad = [];
        let { s, keys } = prepared(I, source(I), 'k-om', ['output', 'mic'], 12);
        const [k1, k2] = keys;
        if (keys.length !== 2) { bad.push('prepareFinished did not create both tracks'); return bad; }
        if (!s.instances[k1].alignment || !s.instances[k2].alignment) bad.push('ready pending tracks were not claimed');
        if (s.mode === 'sidecars') bad.push('promoted before any evidence');
        let out = I.reduce(s, at('snapshot', V(12), { [k1]: S(12), [k2]: S(0, { seeking: true }) }, { key: k1 }));
        if (out.state.mode === 'sidecars' || out.state.instances[k1].role !== 'pending') bad.push('promoted with one track still seeking');
        out = I.reduce(out.state, at('snapshot', V(12), { [k1]: S(12), [k2]: S(12) }, { key: k2 }));
        const st = out.state;
        if (st.mode !== 'sidecars' || st.instances[k1].role !== 'active' || st.instances[k2].role !== 'active') bad.push('did not promote once both tracks aligned');
        if (st.request) bad.push('request survived its promotion');
        const applied = reports(out, 'selectionApplied')[0];
        if (!applied || applied.selectionKey !== 'k-om') bad.push('promotion not reported as selectionApplied');
        if (!audible(I, st, k1) || !audible(I, st, k2)) bad.push('promoted set not audible');
        return bad;
      };

      // Promotion re-checks the live samples: a track seeking or drifted at the
      // moment of promotion blocks it, and an empty preparation fails the request.
      const promotionChecksLiveSamples = (I) => {
        const bad = [];
        let { s, keys } = prepared(I, source(I), 'k-om', ['output', 'mic'], 12);
        const [k1, k2] = keys;
        s = I.reduce(s, at('snapshot', V(12), { [k1]: S(12), [k2]: S(11) }, { key: k1 })).state;
        // k1 settled; now k2 lands while k1 is seen seeking again.
        const out = I.reduce(s, at('snapshot', V(12), { [k1]: S(12, { seeking: true }), [k2]: S(12) }, { key: k2 }));
        if (out.state.mode === 'sidecars') bad.push('promoted while a prepared track was seeking');
        const empty = I.reduce(source(I), sel('k-x', ['output', 'mic']));
        const failed = I.reduce(empty.state, at('prepareFinished', V(0), {}, { requestId: startCmd(empty).requestId, files: [] }));
        if (failed.state.request || !reports(failed, 'requestFailed').length) bad.push('an empty preparation did not fail the request');
        return bad;
      };

      // D4: a stale preparation result creates nothing; the latest selection is
      // prepared next with the live protected paths; single-flight throughout.
      const staleResultsCreateNothing = (I) => {
        const bad = [];
        const one = I.reduce(source(I), sel('k-1', ['output', 'mic']));
        const r1 = startCmd(one);
        const two = I.reduce(one.state, sel('k-2', ['mic']));
        if (startCmd(two)) bad.push('started a second preparation while one is in flight');
        const done = I.reduce(two.state, at('prepareFinished', V(0), {}, { requestId: r1.requestId, files: files(['output', 'mic']) }));
        if (createdKeys(done).length) bad.push('a stale result created elements');
        if (reports(done, 'selectionApplied').length || reports(done, 'requestFailed').length) bad.push('a stale result reported');
        const r2 = startCmd(done);
        if (!r2 || JSON.stringify(r2.trackIds) !== JSON.stringify(['mic'])) bad.push('the latest selection was not prepared next');
        const unknown = I.reduce(done.state, at('prepareFinished', V(0), {}, { requestId: 999, files: files(['mic']) }));
        if (createdKeys(unknown).length) bad.push('an unknown result created elements');
        if (r2) {
          const made = I.reduce(done.state, at('prepareFinished', V(0), {}, { requestId: r2.requestId, files: files(['mic']) }));
          if (createdKeys(made).length !== 1) bad.push('the current result did not create its element');
        }
        return bad;
      };

      // A new selection discards the previous request's prepared elements; direct,
      // muted and re-selecting the active set cancel it; a duplicate is a no-op.
      const supersededRequestDiscardsPending = (I) => {
        const bad = [];
        const { s, keys } = prepared(I, source(I), 'k-om', ['output', 'mic'], 12);
        const next = I.reduce(s, sel('k-m', ['mic']));
        for (const k of keys) {
          if (next.state.instances[k]) bad.push('superseded pending ' + k + ' survived');
          if (!next.commands.some((c) => c.type === 'dispose' && c.key === k)) bad.push('superseded pending ' + k + ' not disposed');
        }
        const startNext = startCmd(next);
        if (!startNext) bad.push('the new selection was not prepared');
        else if (startNext.protectedPaths.some((path) => keys.some((k) => s.instances[k].path === path))) bad.push('discarded paths still protected');
        const dup = I.reduce(next.state, sel('k-m', ['mic']));
        if (JSON.stringify(dup.state) !== JSON.stringify(next.state) || dup.commands.length) bad.push('a duplicate selection was not a no-op');
        const direct = I.reduce(s, at('selectTracks', V(12), {}, { clipPath: CLIP, sourceGeneration: 1, trackIds: ['output'], selectionKey: 'k-o', kind: 'direct' }));
        if (direct.state.request || keys.some((k) => direct.state.instances[k]) || direct.state.mode !== 'direct') bad.push('direct did not cancel the request');
        if (!reports(direct, 'selectionApplied').length) bad.push('direct not reported as applied');
        return bad;
      };

      // The remembered active selection resets on rollback, source change and clear,
      // so selecting it again prepares it instead of being swallowed as a no-op.
      const activeSelectionResets = (I) => {
        const bad = [];
        let { s, keys } = prepared(I, source(I), 'k-om', ['output', 'mic'], 12);
        s = I.reduce(s, at('snapshot', V(12), samplesFor(keys, () => S(12)), { key: keys[0] })).state;
        if (s.mode !== 'sidecars') { bad.push('setup: not promoted'); return bad; }
        const same = I.reduce(s, sel('k-om', ['output', 'mic']));
        if (startCmd(same)) bad.push('re-selecting the live active set started a preparation');
        for (const [label, e] of [
          ['clearSidecars', { type: 'clearSidecars', mode: 'direct' }],
          ['sourceChanged', { type: 'sourceChanged', clipPath: CLIP, sourceGeneration: 1 }],
          ['instanceFailed', at('instanceFailed', V(12), {}, { key: keys[0] })],
        ]) {
          const after = I.reduce(s, e).state;
          if (after.activeSelection) bad.push('after ' + label + ', the active selection was remembered');
          const again = I.reduce(after, sel('k-om', ['output', 'mic']));
          if (!startCmd(again)) bad.push('after ' + label + ', re-selecting the old set was swallowed');
        }
        return bad;
      };

      // A prepared request that fails (element error, retries, play rejected twice)
      // leaves the active set playing and reports requestFailed.
      const pendingFailureKeepsActive = (I) => {
        const bad = [];
        let { s, keys } = prepared(I, source(I), 'k-om', ['output', 'mic'], 12);
        s = I.reduce(s, at('snapshot', V(12), samplesFor(keys, () => S(12)), { key: keys[0] })).state;
        const active = keys;
        const second = prepared(I, s, 'k-m', ['mic'], 12);
        const [p1] = second.keys;
        const failed = I.reduce(second.s, at('instanceFailed', V(12), {}, { key: p1 }));
        if (failed.state.request || failed.state.instances[p1]) bad.push('a failed pending element did not fail its request');
        if (!reports(failed, 'requestFailed').length) bad.push('requestFailed not reported');
        if (!active.every((k) => failed.state.instances[k] && failed.state.instances[k].role === 'active' && audible(I, failed.state, k))) bad.push('the active set did not survive a pending failure');
        if (failed.state.mode !== 'sidecars') bad.push('a pending failure changed the mode');
        let r = second.s;
        let gone = false;
        for (let i = 0; i < 10 && !gone; i++) {
          const out = I.reduce(r, at('snapshot', V(12), Object.assign(samplesFor(active, () => S(12)), { [p1]: S(5) }), { key: p1 }));
          r = out.state;
          gone = reports(out, 'requestFailed').length > 0;
        }
        if (!gone) bad.push('pending retries never failed the request');
        if (!active.every((k) => r.instances[k] && audible(I, r, k))) bad.push('pending retries took the active set down');
        return bad;
      };

      // Preparation failures: FFmpeg missing is its own report (with the clip for the
      // retry guard), stale failures report nothing and start the queued request.
      const prepareFailureReports = (I) => {
        const bad = [];
        const one = I.reduce(source(I), sel('k-1', ['output', 'mic']));
        const r1 = startCmd(one);
        const ff = I.reduce(one.state, at('prepareFailed', V(0), {}, { requestId: r1.requestId, kind: 'ffmpeg-missing', error: 'no ffmpeg' }));
        const missing = reports(ff, 'ffmpegMissing')[0];
        if (!missing || missing.clipPath !== CLIP || JSON.stringify(missing.trackIds) !== JSON.stringify(['output', 'mic'])) bad.push('ffmpeg-missing not reported with its clip and tracks');
        if (ff.state.request) bad.push('ffmpeg-missing left the request alive');
        const two = I.reduce(one.state, sel('k-2', ['mic']));
        const stale = I.reduce(two.state, at('prepareFailed', V(0), {}, { requestId: r1.requestId, kind: 'error', error: 'boom' }));
        if (stale.commands.some((c) => c.type === 'report' && c.kind !== 'audio-output')) bad.push('a stale failure reported');
        if (!startCmd(stale) || !stale.state.request) bad.push('a stale failure did not start the queued request');
        return bad;
      };

      // A prepared set follows the user: held by a video seek, re-aligned after it,
      // and woken by the video's metadata when it was not ready before.
      const pendingFollowsTransport = (I) => {
        const bad = [];
        let { s, keys } = prepared(I, source(I), 'k-om', ['output', 'mic'], 12);
        const seekStart = I.reduce(s, at('videoSeekStart', V(12), samplesFor(keys, () => S(12)), { target: 40 }));
        if (!keys.every((k) => seekStart.state.instances[k].alignment && seekStart.state.instances[k].alignment.phase === 'held')) bad.push('a video seek did not hold the prepared set');
        const seeked = I.reduce(seekStart.state, at('videoSeeked', V(40), samplesFor(keys, () => S(12))));
        if (!keys.every((k) => cmds(seeked, 'seek', k).length)) bad.push('videoSeeked did not re-align the prepared set');
        if (seeked.state.mode === 'sidecars') bad.push('promoted right after a video seek');
        // The video has no metadata yet: evidence cannot clear, so the metadata event wakes it.
        const early = I.reduce(seeked.state, at('snapshot', V(40, { readyState: 0 }), samplesFor(keys, () => S(40)), { key: keys[0] }));
        if (early.state.mode === 'sidecars') bad.push('promoted before the video had metadata');
        const woke = I.reduce(early.state, at('videoMetadata', V(40), samplesFor(keys, () => S(40))));
        if (woke.state.mode !== 'sidecars') bad.push('videoMetadata did not wake the aligned set into promotion');
        // A prepared element first seen playable at a play gets exactly one initial
        // claim (one seek, one play), not an extra unsought play from the transport.
        let fresh = I.reduce(source(I), sel('k-m', ['mic']));
        fresh = I.reduce(fresh.state, at('prepareFinished', V(5), {}, { requestId: startCmd(fresh).requestId, files: files(['mic']) }));
        const [m] = createdKeys(fresh);
        const played = I.reduce(fresh.state, at('videoPlay', V(5, { paused: false }), { [m]: S(0, { readyState: 4 }) }));
        if (cmds(played, 'play', m).length !== 1 || cmds(played, 'seek', m).length !== 1) bad.push('a newly ready prepared element got ' + cmds(played, 'play', m).length + ' plays and ' + cmds(played, 'seek', m).length + ' seeks at a play');
        return bad;
      };

      // A rollback of the active set cancels the request too: the review player reverts
      // to direct playback, so a replacement must not promote behind that revert, even
      // when it finishes aligning in the same transition.
      const rollbackCancelsTheRequest = (I) => {
        const bad = [];
        let { s, keys } = prepared(I, source(I), 'k-om', ['output', 'mic'], 12);
        s = I.reduce(s, at('snapshot', V(12), samplesFor(keys, () => S(12)), { key: keys[0] })).state;
        const next = prepared(I, s, 'k-m', ['mic'], 12);
        const [p] = next.keys;
        // One event: the active set fails (an element error) while the replacement lands.
        const out = I.reduce(next.s, at('instanceFailed', V(12), Object.assign(samplesFor(keys, () => S(12)), { [p]: S(12) }), { key: keys[0] }));
        if (out.state.request) bad.push('the request survived the rollback');
        if (out.state.instances[p]) bad.push('the replacement element survived the rollback');
        if (out.commands.some((c) => c.type === 'report' && c.kind === 'selectionApplied')) bad.push('a replacement was promoted behind the rollback');
        if (out.state.mode !== 'direct') bad.push('the rollback did not return to direct playback');
        const later = I.reduce(out.state, at('snapshot', V(12), { [p]: S(12) }, { key: p }));
        if (later.state.mode !== 'direct') bad.push('a replacement promoted after the rollback');
        return bad;
      };

      // play() on an ended element restarts it from 0: a sidecar that ran out a few ms
      // ahead of the playhead is re-planned (seek, then play), never played directly.
      const endedSidecarIsNeverRestarted = (I) => {
        const bad = [];
        let s = fold(I, [
          { type: 'register', key: 'b1', trackId: 'mic', path: 'p/b1.m4a' },
          { type: 'instanceReady', key: 'b1', duration: 4.46 },
          { type: 'promote', keys: ['b1'] },
          { type: 'setOutput', mode: 'sidecars', userMuted: false, volume: 1 },
          at('videoPlay', V(4.2, { paused: false }), { b1: S(4.2, { paused: false, duration: 4.46 }) }),
        ]).s;
        const ended = S(4.46, { ended: true, paused: true, duration: 4.46 });
        const tick = I.reduce(s, at('driftTick', V(4.45, { paused: false }), { b1: ended }));
        const plays = cmds(tick, 'play', 'b1');
        const seeks = cmds(tick, 'seek', 'b1');
        if (plays.length && !seeks.length) bad.push('an ended sidecar was played without a seek (restarts it from 0)');
        // After the playhead passes its end it is exhausted: left alone.
        const past = I.reduce(s, at('driftTick', V(4.47, { paused: false }), { b1: ended }));
        if (cmds(past, 'play', 'b1').length) bad.push('an exhausted sidecar was played');
        // A resume while it sits ended inside its span seeks it first.
        const paused = I.reduce(s, at('videoPause', V(4.3), { b1: S(4.3, { duration: 4.46 }) })).state;
        const resume = I.reduce(paused, at('videoPlay', V(4.3, { paused: false }), { b1: S(4.46, { ended: true, paused: true, duration: 4.46 }) }));
        if (cmds(resume, 'play', 'b1').length && !cmds(resume, 'seek', 'b1').length) bad.push('a resume played an ended sidecar without a seek');
        return bad;
      };

      return {
        endedSidecarIsNeverRestarted,
        rollbackCancelsTheRequest,
        promotionWaitsForAlignedPendingSet, promotionChecksLiveSamples, staleResultsCreateNothing,
        supersededRequestDiscardsPending, activeSelectionResets, pendingFailureKeepsActive,
        prepareFailureReports, pendingFollowsTransport,
        flyingSeekLeadsThePlayhead, playingClearToleranceIsTight, leadAdaptsPerInstance,
        endZoneWaitsInsteadOfClamping, stalledSeekRetries, playRejectionRetriesOnceThenRollsBack,
        rateChangeReplans, endZoneReopensWhenRoomReturns,
        sourceChangeNeverUnmutesAClaim, clampedEndClearsAsExhausted,
        unrelatedEventsDoNotRetry, unseenVideoSeekEntersTheGate, playableSampleMakesAnInstanceReady,
        outputMatchesLegacyDecision, promotionIsAtomic, clearingSidecarsDisposesTheActiveSet,
        registrationRejectsDuplicates, auditRecordsBothDirections,
        seekGateMutesUntilEvidence, playingScrubNeedsLandedSeek, outputChangesCannotUnmuteAClaim,
        clearingNeedsPostClaimEvidence, missedSeekedRecoversWithoutClearing,
        transportNeverPlaysAnExhaustedTrack, driftCorrectionsClaim, exhaustedRetriesStayMuted,
        transportChangeReplansClaims,
      };
    })();
    "#;
    ctx.eval(Source::from_bytes(harness))
        .unwrap_or_else(|e| panic!("audio output harness evaluates: {e}"));
    ctx
}

fn audio_prop(ctx: &mut Context, name: &str, impl_name: &str) -> String {
    eval(ctx, &format!("AudioProps.{name}(AudioImpls.{impl_name}).join('\\n')"))
}

macro_rules! audio_property {
    ($holds:ident, $rejects:ident, $prop:literal, $mutant:literal) => {
        #[test]
        fn $holds() {
            let mut ctx = audio_output_props_context();
            assert_eq!(audio_prop(&mut ctx, $prop, "Real"), "");
        }

        /// The property must reject its targeted mutant, or it pins nothing.
        #[test]
        fn $rejects() {
            let mut ctx = audio_output_props_context();
            assert!(
                !audio_prop(&mut ctx, $prop, $mutant).is_empty(),
                "property `{}` passed the `{}` mutant and so proves nothing",
                $prop,
                $mutant
            );
        }
    };
}

audio_property!(
    audio_output_map_reproduces_the_legacy_decision,
    audio_output_map_property_rejects_an_audible_pending_set,
    "outputMatchesLegacyDecision",
    "PendingAudible"
);

audio_property!(
    audio_promotion_is_atomic,
    audio_promotion_property_rejects_a_non_atomic_promote,
    "promotionIsAtomic",
    "NonAtomicPromote"
);

audio_property!(
    audio_clearing_sidecars_disposes_the_active_set,
    audio_clearing_property_rejects_a_leaked_active_set,
    "clearingSidecarsDisposesTheActiveSet",
    "ClearLeaksActive"
);

audio_property!(
    audio_registration_rejects_duplicate_keys,
    audio_registration_property_rejects_an_overwriting_register,
    "registrationRejectsDuplicates",
    "RegisterOverwrites"
);

audio_property!(
    audio_seek_gate_mutes_until_post_claim_evidence,
    audio_seek_gate_property_rejects_a_skipped_claim,
    "seekGateMutesUntilEvidence",
    "SkipClaim"
);

audio_property!(
    audio_playing_scrub_needs_a_landed_sidecar_seek,
    audio_playing_scrub_property_rejects_trusting_a_seeking_sidecar,
    "playingScrubNeedsLandedSeek",
    "IgnoresSidecarSeeking"
);

audio_property!(
    audio_output_changes_cannot_unmute_a_claim,
    audio_output_change_property_rejects_a_map_ignoring_claims,
    "outputChangesCannotUnmuteAClaim",
    "MapIgnoresClaims"
);

audio_property!(
    audio_clearing_needs_post_claim_evidence,
    audio_clearing_property_rejects_same_transition_evidence,
    "clearingNeedsPostClaimEvidence",
    "SameTransitionClear"
);

/// The deadband boundary is pinned too: a tolerance 1 ms too wide must fail.
#[test]
fn audio_clearing_property_rejects_an_off_by_boundary_tolerance() {
    let mut ctx = audio_output_props_context();
    assert!(!audio_prop(&mut ctx, "clearingNeedsPostClaimEvidence", "OffByBoundary").is_empty());
}

audio_property!(
    audio_missed_seeked_recovers_without_clearing,
    audio_missed_seeked_property_rejects_clearing_on_recovery,
    "missedSeekedRecoversWithoutClearing",
    "RecoveryClears"
);

audio_property!(
    audio_transport_never_plays_an_exhausted_track,
    audio_transport_property_rejects_playing_an_exhausted_track,
    "transportNeverPlaysAnExhaustedTrack",
    "PlaysExhausted"
);

audio_property!(
    audio_drift_corrections_claim_before_seeking,
    audio_drift_property_rejects_an_audible_seek,
    "driftCorrectionsClaim",
    "DriftSeeksAudible"
);

audio_property!(
    audio_exhausted_retries_stay_muted,
    audio_retry_property_rejects_a_timeout_clearing,
    "exhaustedRetriesStayMuted",
    "RetryClears"
);

audio_property!(
    audio_transport_change_replans_claims,
    audio_replan_property_rejects_a_stale_claim,
    "transportChangeReplansClaims",
    "KeepsStaleClaim"
);

audio_property!(
    audio_flying_seek_leads_the_playhead,
    audio_flying_seek_property_rejects_a_leadless_seek,
    "flyingSeekLeadsThePlayhead",
    "NoLead"
);

audio_property!(
    audio_playing_clear_tolerance_is_tight,
    audio_playing_tolerance_property_rejects_a_paused_sidecar,
    "playingClearToleranceIsTight",
    "IgnoresSidecarPaused"
);

/// The 0.04 s playing boundary is pinned too: a tolerance 1 ms too wide must fail.
#[test]
fn audio_playing_tolerance_property_rejects_an_off_by_boundary_tolerance() {
    let mut ctx = audio_output_props_context();
    assert!(!audio_prop(&mut ctx, "playingClearToleranceIsTight", "OffByBoundary").is_empty());
}

audio_property!(
    audio_lead_adapts_per_instance,
    audio_lead_property_rejects_a_shared_lead,
    "leadAdaptsPerInstance",
    "SharedLead"
);

audio_property!(
    audio_end_zone_waits_instead_of_clamping,
    audio_end_zone_property_rejects_a_clamped_seek,
    "endZoneWaitsInsteadOfClamping",
    "ClampsIntoEnd"
);

audio_property!(
    audio_stalled_seek_retries,
    audio_stalled_seek_property_rejects_no_retry,
    "stalledSeekRetries",
    "NoStallRetry"
);

audio_property!(
    audio_play_rejection_retries_once_then_rolls_back,
    audio_play_rejection_property_rejects_ignoring_play_ids,
    "playRejectionRetriesOnceThenRollsBack",
    "IgnoresPlayId"
);

audio_property!(
    audio_rate_change_replans,
    audio_rate_change_property_rejects_no_replan,
    "rateChangeReplans",
    "RateNoReplan"
);

audio_property!(
    audio_end_zone_reopens_when_room_returns,
    audio_end_zone_reopen_property_rejects_a_stranded_end_zone,
    "endZoneReopensWhenRoomReturns",
    "EndZoneNeverReopens"
);

audio_property!(
    audio_ended_sidecar_is_never_restarted,
    audio_ended_sidecar_property_rejects_playing_an_ended_element,
    "endedSidecarIsNeverRestarted",
    "PlaysEndedElement"
);

audio_property!(
    audio_rollback_cancels_the_request,
    audio_rollback_property_rejects_a_surviving_request,
    "rollbackCancelsTheRequest",
    "RollbackKeepsRequest"
);

audio_property!(
    audio_promotion_waits_for_an_aligned_pending_set,
    audio_promotion_property_rejects_promoting_on_ready,
    "promotionWaitsForAlignedPendingSet",
    "PromoteOnReady"
);

audio_property!(
    audio_promotion_checks_live_samples,
    audio_promotion_samples_property_rejects_ignoring_samples,
    "promotionChecksLiveSamples",
    "PromoteIgnoresSamples"
);

audio_property!(
    audio_stale_results_create_nothing,
    audio_stale_results_property_rejects_creating_for_stale,
    "staleResultsCreateNothing",
    "CreatesForStale"
);

audio_property!(
    audio_superseded_request_discards_pending,
    audio_superseded_property_rejects_kept_pending,
    "supersededRequestDiscardsPending",
    "KeepsSupersededPending"
);

audio_property!(
    audio_active_selection_resets,
    audio_active_selection_property_rejects_a_sticky_selection,
    "activeSelectionResets",
    "StickyActiveSelection"
);

audio_property!(
    audio_pending_failure_keeps_the_active_set,
    audio_pending_failure_property_rejects_rolling_back_active,
    "pendingFailureKeepsActive",
    "PendingFailureRollsBackActive"
);

audio_property!(
    audio_prepare_failures_report_correctly,
    audio_prepare_failure_property_rejects_stale_reports,
    "prepareFailureReports",
    "ReportsStaleFailure"
);

audio_property!(
    audio_pending_set_follows_transport,
    audio_pending_transport_property_rejects_ignoring_seeks,
    "pendingFollowsTransport",
    "PendingIgnoresSeek"
);

audio_property!(
    audio_source_change_never_unmutes_a_claim,
    audio_source_change_property_rejects_clearing_claims_in_place,
    "sourceChangeNeverUnmutesAClaim",
    "SourceChangeClearsClaims"
);

audio_property!(
    audio_clamped_end_clears_as_exhausted,
    audio_clamped_end_property_rejects_an_ended_only_rule,
    "clampedEndClearsAsExhausted",
    "ExhaustedNeedsEnded"
);

audio_property!(
    audio_unrelated_events_do_not_retry,
    audio_retry_property_rejects_retrying_on_any_event,
    "unrelatedEventsDoNotRetry",
    "RetriesOnAnyEvent"
);

audio_property!(
    audio_unseen_video_seek_enters_the_gate,
    audio_unseen_seek_property_rejects_an_open_gate,
    "unseenVideoSeekEntersTheGate",
    "NoUnseenSeekEntry"
);

audio_property!(
    audio_playable_sample_makes_an_instance_ready,
    audio_ready_property_rejects_event_only_readiness,
    "playableSampleMakesAnInstanceReady",
    "ReadyOnlyFromEvent"
);

audio_property!(
    audio_audit_records_both_directions_with_context,
    audio_audit_property_rejects_a_mutes_only_audit,
    "auditRecordsBothDirections",
    "AuditMutesOnly"
);

#[test]
fn audio_claim_with_no_current_data_retries_then_rolls_back() {
    let mut ctx = player_core_context();
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        const reduce = PlayerCore.audioOutputReduce;
        let state = PlayerCore.createAudioOutputState();
        const clipPath = 'clip.mp4', sourceGeneration = 4;
        for (const event of [
          { type: 'sourceChanged', clipPath, sourceGeneration },
          { type: 'register', key: 'a1', trackId: 'mic' },
          { type: 'instanceReady', key: 'a1', duration: 60 },
          { type: 'promote', keys: ['a1'] },
        ]) state = reduce(state, event).state;
        const observe = (type, now) => reduce(state, {
          type, target: 10,
          video: { playheadTime: 10, paused: false, seeking: false, readyState: 4, now },
          sidecars: { a1: { currentTime: 10, paused: false, seeking: false, readyState: 1, duration: 60 } },
        });
        state = observe('videoPlay', 0).state;
        state = observe('videoSeekStart', 0).state;
        state = observe('videoSeeked', 0).state;
        const early = observe('driftTick', 1000);
        const retries = [];
        let failure;
        for (let i = 1; i <= 6; i++) {
          const result = observe('driftTick', i * 1001);
          state = result.state;
          if (state.instances.a1) retries.push(state.instances.a1.alignment.retries);
          failure = result.commands.find((command) => command.kind === 'rollback');
        }
        return [early.commands.length, retries, state.mode, Object.keys(state.instances),
          failure?.detail.includes('stalled'), failure?.clipPath, failure?.sourceGeneration];
      })()
    "#), r#"[0,[1,2,3,4,5],"direct",[],true,"clip.mp4",4]"#);
}

#[test]
fn audio_ready_events_only_update_readiness_or_new_finite_duration() {
    let mut ctx = player_core_context();
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        const reduce = PlayerCore.audioOutputReduce;
        const state = reduce(PlayerCore.createAudioOutputState(), { type: 'register', key: 'a1' }).state;
        const ready = (s, duration) => reduce(s, {
          type: 'instanceReady', key: 'a1', duration,
          video: { seeking: false, readyState: 4 }, sidecars: {},
        });
        const first = ready(state, Infinity).state;
        const repeated = ready(first, NaN);
        const finite = ready(first, 60).state;
        return [first.instances.a1.ready, repeated.state === first, repeated.commands,
          finite.instances.a1.duration, ready(finite, 60).state === finite,
          ready(finite, NaN).state === finite, ready(finite, 62).state.instances.a1.duration];
      })()
    "#), "[true,true,[],60,true,true,62]");
}

#[test]
fn duplicate_ready_event_can_settle_an_existing_claim_from_live_evidence() {
    let mut ctx = player_core_context();
    assert_eq!(eval(&mut ctx, r#"
      (() => {
        const reduce = PlayerCore.audioOutputReduce;
        let state = PlayerCore.createAudioOutputState();
        for (const event of [
          { type: 'register', key: 'a1', trackId: 'mic' },
          { type: 'instanceReady', key: 'a1', duration: 60 },
          { type: 'promote', keys: ['a1'] },
          { type: 'videoSeekStart', target: 10 },
        ]) state = reduce(state, event).state;
        const video = { playheadTime: 10, paused: true, seeking: false, readyState: 4 };
        state = reduce(state, { type: 'videoSeeked', video, sidecars: {} }).state;
        if (!state.instances.a1.alignment) throw new Error('missing seek claim');
        return reduce(state, {
          type: 'instanceReady', key: 'a1', duration: 60, video,
          sidecars: { a1: { currentTime: 10, paused: true, seeking: false, duration: 60, readyState: 4 } },
        }).state.instances.a1.alignment === null;
      })()
    "#), "true");
}

#[test]
fn audio_selection_cannot_prepare_without_a_live_source() {
    let mut ctx = player_core_context();
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        const reduce = PlayerCore.audioOutputReduce;
        const clipPath = 'broken.mp4', sourceGeneration = 1;
        const active = reduce(PlayerCore.createAudioOutputState(),
          { type: 'sourceChanged', clipPath, sourceGeneration }).state;
        const cleared = reduce(active, { type: 'sourceChanged', clipPath: null, sourceGeneration: null }).state;
        const select = (clipPath, sourceGeneration) => reduce(cleared, {
          type: 'selectTracks', clipPath, sourceGeneration, trackIds: ['mic'],
          selectionKey: 'mic', kind: 'sidecars',
        });
        return [cleared.source.clipPath, cleared.source.generation,
          select(clipPath, sourceGeneration).commands, select(null, null).commands];
      })()
    "#), "[null,null,[],[]]");
}

// --- Review audio executor behavior (#110 Slice 0, against mock media elements) ---

/// Loads player-core and the real `review-audio-output.js` with mock media elements
/// that record every operation in `Ops.log`.
fn audio_executor_context() -> Context {
    let mut ctx = player_core_context();
    let mocks = r#"
    globalThis.Ops = { log: [] };
    globalThis.AbortController = class {
      signal = { aborted: false };
      abort() { this.signal.aborted = true; }
    };
    const mockMedia = (name) => {
      let muted = false;
      let volume = 1;
      let time = 0;
      const listeners = {};
      return {
        name, seeking: false, paused: true, ended: false, duration: 60, readyState: 4, playbackRate: 1,
        get currentTime() { return time; },
        // A seek on a loaded element is in flight until the test fires `seeked`.
        set currentTime(value) { Ops.log.push(name + ' seek ' + value); time = value; this.seeking = !this.noSeek; },
        get muted() { return muted; },
        set muted(value) { Ops.log.push(name + (value ? ' mute' : ' unmute')); muted = value; },
        get volume() { return volume; },
        set volume(value) { volume = value; if (this.onVolume) this.onVolume(value); },
        pause() { Ops.log.push(name + ' pause'); this.paused = true; },
        play() { Ops.log.push(name + ' play'); this.paused = false; return Promise.resolve(); },
        load() { Ops.log.push(name + ' load'); },
        removeAttribute(attr) { Ops.log.push(name + ' remove ' + attr); this.fire('error'); },
        set src(value) { Ops.log.push(name + ' src'); },
        addEventListener(type, fn, options = {}) {
          (listeners[type] = listeners[type] || []).push({ fn, options });
        },
        fire(type) {
          if (type === 'seeked') this.seeking = false;
          for (const listener of [...(listeners[type] || [])]) {
            const { fn, options } = listener;
            if (options.signal?.aborted) continue;
            if (options.once) listeners[type].splice(listeners[type].indexOf(listener), 1);
            fn();
          }
        },
      };
    };
    globalThis.video = mockMedia('video');
    globalThis.reviewPlayheadTime = () => video.currentTime;
    globalThis.simpleTrimMode = false;
    globalThis.trimEnd = 0;
    globalThis.Invokes = [];
    globalThis.invoke = (name, args) => { Invokes.push([name, args]); return new Promise(() => {}); };
    globalThis.ffmpegRuntimeUnavailable = () => false;
    // Drives a selection through the real reducer and executor: select, finish the
    // preparation, fire canplay (claims seek the paused sidecars to the playhead),
    // then optionally `seeked` (evidence; the last one promotes the set).
    let selectionSeq = 0;
    globalThis.selectAndPrepare = (ids) => {
      if (reviewAudioOutputState.source.clipPath !== 'c.mp4') {
        dispatchReviewAudioOutput({ type: 'sourceChanged', clipPath: 'c.mp4', sourceGeneration: 1 });
        dispatchReviewAudioOutput({ type: 'setOutput', userMuted: false, volume: 1 });
      }
      selectionSeq += 1;
      dispatchReviewAudioOutput({ type: 'selectTracks', clipPath: 'c.mp4', sourceGeneration: 1, trackIds: ids, selectionKey: ids.join('+') + '#' + selectionSeq, kind: 'sidecars' });
      const id = reviewAudioOutputState.request.id;
      dispatchReviewAudioOutput({ type: 'prepareFinished', requestId: id, files: ids.map((t) => ({ trackId: t, path: 'p/' + t + '.m4a' })) });
      const keys = reviewAudioOutputState.request.keys.slice();
      return keys.map((key) => ({ key, element: reviewAudioElements.get(key) }));
    };
    globalThis.makeActive = (ids) => {
      const set = selectAndPrepare(ids);
      for (const s of set) s.element.fire('canplay');
      for (const s of set) s.element.fire('seeked');
      return set;
    };
    let audioCount = 0;
    globalThis.Audio = function () { audioCount += 1; return mockMedia('audio' + audioCount); };
    globalThis.convertFileSrc = (path) => 'asset://' + path;
    globalThis.performance = { now: () => 0 };
    globalThis.console = { warn: () => {} };
    "#;
    ctx.eval(Source::from_bytes(mocks))
        .unwrap_or_else(|e| panic!("mocks evaluate: {e}"));
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/review-audio-output.js");
    let source = fs::read_to_string(path).expect("read review-audio-output.js");
    ctx.eval(Source::from_bytes(&source))
        .unwrap_or_else(|e| panic!("review-audio-output.js evaluates: {e}"));
    ctx
}

#[test]
fn audio_executor_creates_silent_elements_and_promotes_mute_dispose_unmute() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, r#"(() => {
      const [a1] = selectAndPrepare(['output']);
      const created = Ops.log.join(',');
      a1.element.fire('canplay');
      a1.element.fire('seeked');
      const [a2] = selectAndPrepare(['mic']);
      a2.element.fire('canplay');
      Ops.log = [];
      a2.element.fire('seeked');
      return created + ' | ' + Ops.log.join(',') + ' | ' + Invokes.map((i) => i[0]).join(',');
    })()"#);
    let parts: Vec<&str> = result.split(" | ").collect();
    assert_eq!(parts[0], "audio1 mute,audio1 src", "a new element is muted before its source");
    assert_eq!(
        parts[1], "audio1 mute,audio1 pause,audio1 remove src,audio1 load,audio2 unmute",
        "promotion (on the new set's evidence) mutes the old set, disposes it, then unmutes the new set"
    );
    assert_eq!(
        parts[2], "prepare_clip_audio_sidecars,prepare_clip_audio_sidecars",
        "each selection is prepared through the Rust command"
    );
}

#[test]
fn audio_executor_observes_canplay_once_and_aborts_listeners_before_disposal() {
    let mut ctx = audio_executor_context();
    assert_eq!(eval_json(&mut ctx, r#"
      (() => {
        const [track] = selectAndPrepare(['mic']);
        const forwarded = [];
        dispatchReviewAudioOutput = (event) => forwarded.push(event.type);
        track.element.fire('canplay');
        track.element.fire('canplay');
        disposeReviewAudioElement(track.key);
        for (const type of ['error', 'seeked', 'playing', 'timeupdate', 'canplay']) track.element.fire(type);
        return forwarded;
      })()
    "#), r#"["instanceReady"]"#);
}

#[test]
fn audio_executor_keeps_a_switch_muted_until_its_seek_lands() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, r#"(() => {
      const [a1] = makeActive(['output']);
      const [a2] = selectAndPrepare(['mic']);
      a2.element.fire('canplay');
      // The prepared sidecar is seeking: the old set still plays, the new one is silent.
      const mid = [a1.element.muted, a2.element.muted, reviewAudioOutputState.instances[a2.key].role].join(',');
      a2.element.fire('seeked');
      const after = [reviewAudioElements.has(a1.key), a2.element.muted, reviewAudioOutputState.instances[a2.key].role].join(',');
      return mid + ' | ' + after;
    })()"#);
    assert_eq!(
        result, "false,true,pending | false,false,active",
        "D3: the switch promotes only once the prepared sidecar's seek landed"
    );
}

#[test]
fn audio_executor_mutes_orphans_and_never_unmutes_them() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, r#"(() => {
      makeActive(['output']);
      const stray = new Audio();
      reviewAudioElements.set('stray', stray);
      stray.muted = false;
      Ops.log = [];
      dispatchReviewAudioOutput({ type: 'setOutput', userMuted: false, volume: 0.5 });
      return Ops.log.join(',') + ' | ' + stray.muted;
    })()"#);
    assert_eq!(result, "audio2 mute | true", "an element the reducer does not know is muted");
}

#[test]
fn audio_executor_audits_every_write_in_both_directions() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, r#"(() => {
      const [a1] = selectAndPrepare(['output']);
      a1.element.fire('canplay');
      Ops.log = [];
      reviewAudioAuditLog = [];
      a1.element.fire('seeked');
      dispatchReviewAudioOutput({ type: 'setOutput', userMuted: true, volume: 1 });
      const writes = Ops.log.filter((op) => / (mute|unmute)$/.test(op)).length;
      return JSON.stringify({
        entries: reviewAudioAuditLog.map((e) => [e.key, e.from, e.to, e.reason, e.role].join(' ')),
        writes,
      });
    })()"#);
    assert_eq!(
        result,
        r#"{"entries":["video false true snapshot video","sidecar-1 true false snapshot active","sidecar-1 false true setOutput active"],"writes":3}"#,
        "every write after the log was enabled is audited, in both directions, with true from/to"
    );
}

#[test]
fn audio_executor_queues_reentrant_dispatches_until_the_transition_completes() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, r#"(() => {
      const [a1] = makeActive(['output']);
      // A handler that dispatches synchronously from inside a transition (here, the
      // volume write in the mute phase) must not be clobbered by the outer transition.
      let fired = false;
      video.onVolume = () => {
        if (fired) return;
        fired = true;
        dispatchReviewAudioOutput({ type: 'setOutput', userMuted: true, volume: 0.4 });
      };
      dispatchReviewAudioOutput({ type: 'setOutput', userMuted: false, volume: 0.4 });
      video.onVolume = null;
      return [a1.element.muted, reviewAudioOutputState.userMuted].join(',');
    })()"#);
    assert_eq!(result, "true,true", "the nested mute survives the outer transition");
}

#[test]
fn audio_executor_drops_queued_events_when_a_transition_throws() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, r#"(() => {
      // A handler queues an event, then the transition throws: the queued event must
      // not be replayed by a later, unrelated dispatch.
      video.onVolume = () => {
        video.onVolume = null;
        dispatchReviewAudioOutput({ type: 'setOutput', mode: 'direct', userMuted: true, volume: 0.3 });
        throw new Error('boom');
      };
      let threw = false;
      try {
        dispatchReviewAudioOutput({ type: 'setOutput', mode: 'direct', userMuted: false, volume: 0.7 });
      } catch (e) { threw = true; }
      const left = reviewAudioDispatchQueue.length;
      const replayed = [];
      const reduce = PlayerCore.audioOutputReduce;
      PlayerCore.audioOutputReduce = (state, event) => { replayed.push(event.volume); return reduce(state, event); };
      dispatchReviewAudioOutput({ type: 'setOutput', mode: 'direct', userMuted: false, volume: 0.9 });
      PlayerCore.audioOutputReduce = reduce;
      return [threw, left, replayed.join('/'), video.volume].join(',');
    })()"#);
    assert_eq!(result, "true,0,0.9,0.9", "the stale queued event was dropped, not replayed");
}

// --- Review audio executor, Slice 1: the seek gate through the real executor ---

/// A ready, promoted, audible sidecar in sidecars mode, with the op log cleared.
const READY_SIDECAR: &str = r#"
  const [a1] = makeActive(['output']);
  const seekVideo = (t) => {
    dispatchReviewAudioOutput({ type: 'videoSeekStart', target: t });
    video.currentTime = t;
  };
  const videoSeeked = () => {
    video.seeking = false;
    dispatchReviewAudioOutput({ type: 'videoSeeked' });
  };
  Ops.log = [];
"#;

#[test]
fn audio_executor_paused_scrub_unmutes_only_after_the_sidecar_seek_lands() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, &format!(r#"(() => {{
      {READY_SIDECAR}
      reviewAudioAuditLog = [];
      seekVideo(30);
      const atSeekStart = Ops.log.join(',');
      Ops.log = [];
      videoSeeked();
      const atSeeked = Ops.log.join(',');
      Ops.log = [];
      a1.element.fire('seeked');
      const atLanded = Ops.log.join(',');
      const unmute = reviewAudioAuditLog.find((e) => e.key === a1.key && e.to === false);
      return [atSeekStart, atSeeked, atLanded, unmute.seeking, unmute.outstanding, unmute.videoSeeking].join(' | ');
    }})()"#));
    assert_eq!(
        result,
        "audio1 mute,audio1 pause,video seek 30 | audio1 pause,audio1 seek 30 | audio1 unmute | false | false | false",
        "muted and paused before the video seeks, re-seeked on videoSeeked, unmuted only on the sidecar's own seeked"
    );
}

#[test]
fn audio_executor_volume_change_mid_seek_does_not_unmute() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, &format!(r#"(() => {{
      {READY_SIDECAR}
      seekVideo(30);
      dispatchReviewAudioOutput({{ type: 'setOutput', userMuted: false, volume: 0.6 }});
      const midVideoSeek = a1.element.muted;
      videoSeeked();
      dispatchReviewAudioOutput({{ type: 'setOutput', userMuted: false, volume: 0.5 }});
      const midSidecarSeek = a1.element.muted;
      a1.element.fire('seeked');
      return [midVideoSeek, midSidecarSeek, a1.element.muted, a1.element.volume].join(',');
    }})()"#));
    assert_eq!(result, "true,true,false,0.5");
}

#[test]
fn audio_executor_playing_scrub_plays_the_sidecar_after_its_seek() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, &format!(r#"(() => {{
      {READY_SIDECAR}
      video.paused = false;
      dispatchReviewAudioOutput({{ type: 'videoPlay' }});
      a1.element.fire('playing');
      Ops.log = [];
      seekVideo(40);
      videoSeeked();
      const ops = Ops.log.join(',');
      a1.element.fire('seeked');
      return ops + ' | ' + a1.element.muted;
    }})()"#));
    assert_eq!(
        result,
        "audio1 mute,audio1 pause,video seek 40,audio1 seek 40.015,audio1 play | false",
        "a playing scrub mutes, seeks ahead by the lead then plays, and unmutes once the seek lands"
    );
}

#[test]
fn audio_executor_observes_a_sidecar_seek_that_never_starts() {
    let mut ctx = audio_executor_context();
    let result = eval(&mut ctx, &format!(r#"(() => {{
      {READY_SIDECAR}
      // The sidecar seek does not start (no `seeked` will come): it is observed at
      // once instead of leaving a paused claim muted with nothing to wake it.
      a1.element.noSeek = true;
      seekVideo(30);
      videoSeeked();
      return [a1.element.muted, reviewAudioOutputState.instances[a1.key].alignment].join(',');
    }})()"#));
    assert_eq!(result, "false,", "the landed no-op seek cleared the claim without a `seeked`");
}

#[test]
fn plugin_status_snapshot_replays_monotonically_ignores_stale_and_clears_on_idle() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            let st = PlayerCore.createPluginStatusState();
            const r1 = PlayerCore.applyPluginStatusSnapshot(st, {
                revision: 2,
                plugin_id: "cs2",
                state: "breaker_tripped",
                diagnostic: "CS2 worker crashed 3 times",
                worker_missing_or_blocked: false,
                breaker_tripped: true,
                partial_saves: true
            });
            st = r1.state;
            // Stale older revision must be ignored.
            const stale = PlayerCore.applyPluginStatusSnapshot(st, {
                revision: 1,
                plugin_id: "cs2",
                state: "running",
                diagnostic: null
            });
            // Hidden session-end idle snapshot clears stale UI cleanly.
            const cleared = PlayerCore.applyPluginStatusSnapshot(st, {
                revision: 3,
                plugin_id: null,
                state: "idle",
                diagnostic: null
            });
            return {
                r1Accepted: r1.accepted,
                r1Breaker: r1.state.breaker_tripped,
                staleAccepted: stale.accepted,
                clearedAccepted: cleared.accepted,
                clearedFlag: cleared.cleared,
                clearedDiag: cleared.state.diagnostic,
                clearedPlugin: cleared.state.plugin_id
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"r1Accepted":true,"r1Breaker":true,"staleAccepted":false,"clearedAccepted":true,"clearedFlag":true,"clearedDiag":null,"clearedPlugin":null}"#
    );
}

#[test]
fn plugin_data_v1_helpers_sanitize_urls_images_and_render_glyph_fallback_and_partial_notice() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const safeHttps = PlayerCore.safeExternalHttpsUrl("https://example.com/round/4");
            const badJs = PlayerCore.safeExternalHttpsUrl("javascript:alert(1)");
            const badHttp = PlayerCore.safeExternalHttpsUrl("http://example.com/");
            const badSvg = PlayerCore.safePluginImageUrl("data:image/svg+xml;base64,PHN2Zz4=");
            const badAsset = PlayerCore.safePluginImageUrl("asset:assets/icon.png");
            const okPng = PlayerCore.safePluginImageUrl("data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==");
            const markers = PlayerCore.pluginReviewMarkers({
                kinds: {
                    player_kill: { category: "kill", label: "Kill", glyph: "✕", icon_ref: null }
                },
                markers: [
                    { id: "k1", t_s: 12.5, kind: "player_kill", actor: "LocalPlayer", involves_local_player: true }
                ]
            });
            const intervals = PlayerCore.pluginReviewIntervals({
                intervals: [
                    {
                        id: "r1",
                        t_start_s: 5,
                        t_end_s: 40,
                        title: "Round 1",
                        subtitle: "CT win",
                        image_ref: "asset:unstripped.png",
                        url: "https://example.com/match/1",
                        estimated: true
                    }
                ]
            }, 30);
            const metaFields = PlayerCore.pluginMetadataFields({
                partial: true,
                metadata_groups: [
                    { kind: "stats", title: "Stats", stats: [{ label: "K/D/A", value: "3/1/1" }] }
                ]
            });
            return {
                safeHttps,
                badJs,
                badHttp,
                badSvg,
                badAsset,
                okPngStarts: okPng.startsWith("data:image/png;base64,"),
                markerGlyph: markers[0].glyph,
                markerIcon: markers[0].icon,
                ivEnd: intervals[0].end,
                ivImage: intervals[0].imageUrl,
                ivUrl: intervals[0].url,
                ivEst: intervals[0].estimated,
                firstMetaType: metaFields[0].type,
                secondMetaValue: metaFields[1].value
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"safeHttps":"https://example.com/round/4","badJs":"","badHttp":"","badSvg":"","badAsset":"","okPngStarts":true,"markerGlyph":"✕","markerIcon":"","ivEnd":30,"ivImage":"","ivUrl":"https://example.com/match/1","ivEst":true,"firstMetaType":"partial_notice","secondMetaValue":"3/1/1"}"#
    );
}

#[test]
fn plugin_markers_use_human_labels_allegiance_and_distinct_categories_in_rail_and_filter() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const markers = PlayerCore.pluginReviewMarkers({
                kinds: {
                    round_start: { category: "info", label: "Round Start", glyph: "round_start" },
                    player_kill: { category: "kill", label: "Kill", glyph: "crosshair" },
                    bomb_planted: { category: "objective", label: "Bomb Planted", glyph: "bomb" }
                },
                markers: [
                    { id: "r14", t_s: 1.0, kind: "round_start", label_override: "Round 14", allegiance: "neutral" },
                    { id: "k1", t_s: 9.2, kind: "player_kill", actor: "Dain", badges: ["HS"], allegiance: "friendly" },
                    { id: "b1", t_s: 4.5, kind: "bomb_planted", allegiance: "enemy" }
                ]
            });
            const rail = markers.map((m) => PlayerCore.gameEventRailItem(m, null, null));
            const options = PlayerCore.timelineMarkerOptions(markers, null, null);
            return {
                texts: rail.map((r) => r.text),
                allegiances: rail.map((r) => r.allegiance),
                categories: options.map((o) => o.category),
                optionCount: options.length,
                sublabels: markers.map((m) => PlayerCore.pluginMarkerSublabel(m))
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"texts":["Round 14","Bomb Planted","Kill · HS · Dain"],"allegiances":["neutral","enemy","friendly"],"categories":["info","objective","kill"],"optionCount":3,"sublabels":["14","",""]}"#
    );
}

#[test]
fn resolve_image_ref_enforces_sinks_routes_native_cdns_and_supports_proxy_hook() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const localOk = PlayerCore.resolveImageRef("assets/markers/kill.png");
            const localMask = PlayerCore.resolveImageRef("assets/markers/kill.png", { sink: "mask" });
            const localTraversal = PlayerCore.resolveImageRef("assets/markers/../kill.png");
            const localBackslash = PlayerCore.resolveImageRef("assets\\markers\\kill.png");
            const localQuery = PlayerCore.resolveImageRef("assets/markers/kill.png?v=1");
            const localSvg = PlayerCore.resolveImageRef("assets/markers/kill.svg");

            const dataPng = PlayerCore.resolveImageRef("data:image/png;base64,a2lsbA==");
            const dataWebp = PlayerCore.resolveImageRef("data:image/webp;base64,a2lsbA==");
            const dataSvg = PlayerCore.resolveImageRef("data:image/svg+xml;base64,PHN2Zz4=");
            const dataJpeg = PlayerCore.resolveImageRef("data:image/jpeg;base64,a2lsbA==");
            const dataEmpty = PlayerCore.resolveImageRef("data:image/png;base64,");

            const badSchemeJs = PlayerCore.resolveImageRef("javascript:alert(1)");
            const badSchemeHttp = PlayerCore.resolveImageRef("http://example.com/a.png");
            const badSchemeFile = PlayerCore.resolveImageRef("file:///C:/secret.png");
            const badRawAsset = PlayerCore.resolveImageRef("asset:assets/icon.png");

            // CSS mask sink MUST reject cross-origin https:// URLs (prevents silent blank pins).
            const httpsMask = PlayerCore.resolveImageRef("https://cdn.example/icon.png", { sink: "mask" });
            const httpsImg = PlayerCore.resolveImageRef("https://cdn.example/icon.png", { sink: "img" });
            const httpsAllowedHost = PlayerCore.resolveImageRef(
                "https://assets.ppy.sh/beatmaps/42/covers/list.jpg",
                { sink: "img", allowedHosts: ["assets.ppy.sh"] }
            );
            const httpsDisallowedHost = PlayerCore.resolveImageRef(
                "https://evil.example/beatmaps/42/covers/list.jpg",
                { sink: "img", allowedHosts: ["assets.ppy.sh"] }
            );

            // safePluginImageUrl rejects local assets/ spoofing and rejects https in mask sink.
            const pluginLocalSpoof = PlayerCore.safePluginImageUrl("assets/markers/kill.png");
            const pluginHttpsMask = PlayerCore.safePluginImageUrl("https://cdn.example/icon.png", { sink: "mask" });
            const pluginHttpsImg = PlayerCore.safePluginImageUrl("https://cdn.example/icon.png", { sink: "img" });

            // M4 proxy hook routes both Data Dragon AND osu! beatmap covers cleanly via /img?scope=&mode=&url=.
            const lolProxy = (url) => PlayerCore.imageProxyUrl(url, "fetch", "league_of_legends");
            const osuProxy = (url) => PlayerCore.imageProxyUrl(url, "fetch", "osu");
            const ddProxied = PlayerCore.playerSummaryFields(
                { champion_name: "Ahri", kills: 5, deaths: 1, assists: 7 },
                [{
                    type: "portrait",
                    source: "player_summary.champion_name",
                    label: "Champion",
                    asset_provider: "riot_data_dragon_champion_square",
                    asset_key_format: "data_dragon_champion"
                }],
                { data_dragon: { version: "16.13.1" }, proxyUrl: lolProxy }
            )[0].asset;
            const osuGeneratedCover = PlayerCore.playRailItem(
                { beatmapset_id: 12345, title: "Track", t_start_s: 1, t_end_s: 10 },
                { proxyUrl: osuProxy }
            ).coverUrl;
            const osuExplicitCover = PlayerCore.playRailItem(
                { cover_url: "https://assets.ppy.sh/beatmaps/99/covers/cover.jpg", title: "Track", t_start_s: 1, t_end_s: 10 },
                { proxyUrl: osuProxy }
            ).coverUrl;
            const osuBadHostCover = PlayerCore.playRailItem(
                { cover_url: "https://evil.example/beatmaps/99/covers/cover.jpg", title: "Track", t_start_s: 1, t_end_s: 10 },
                { proxyUrl: osuProxy }
            ).coverUrl;
            const osuBadCover = PlayerCore.playRailItem(
                { cover_url: "javascript:alert(1)", title: "Track", t_start_s: 1, t_end_s: 10 }
            ).coverUrl;

            return {
                localOk,
                localMask,
                localTraversal,
                localBackslash,
                localQuery,
                localSvg,
                dataPngOk: dataPng === "data:image/png;base64,a2lsbA==",
                dataWebpOk: dataWebp === "data:image/webp;base64,a2lsbA==",
                dataSvg,
                dataJpeg,
                dataEmpty,
                badSchemeJs,
                badSchemeHttp,
                badSchemeFile,
                badRawAsset,
                httpsMask,
                httpsImg,
                httpsAllowedHost,
                httpsDisallowedHost,
                pluginLocalSpoof,
                pluginHttpsMask,
                pluginHttpsImg,
                ddProxiedStarts: ddProxied.startsWith("http://clipline-img.localhost/img?scope=league_of_legends&mode=fetch&url=https%3A%2F%2Fddragon.leagueoflegends.com%2F"),
                osuGeneratedStarts: osuGeneratedCover.startsWith("http://clipline-img.localhost/img?scope=osu&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Fbeatmaps%2F12345%2Fcovers%2Flist.jpg"),
                osuExplicitStarts: osuExplicitCover.startsWith("http://clipline-img.localhost/img?scope=osu&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Fbeatmaps%2F99%2Fcovers%2Fcover.jpg"),
                osuBadHostCover,
                osuBadCover
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"localOk":"assets/markers/kill.png","localMask":"assets/markers/kill.png","localTraversal":"","localBackslash":"","localQuery":"","localSvg":"","dataPngOk":true,"dataWebpOk":true,"dataSvg":"","dataJpeg":"","dataEmpty":"","badSchemeJs":"","badSchemeHttp":"","badSchemeFile":"","badRawAsset":"","httpsMask":"","httpsImg":"https://cdn.example/icon.png","httpsAllowedHost":"https://assets.ppy.sh/beatmaps/42/covers/list.jpg","httpsDisallowedHost":"","pluginLocalSpoof":"","pluginHttpsMask":"","pluginHttpsImg":"https://cdn.example/icon.png","ddProxiedStarts":true,"osuGeneratedStarts":true,"osuExplicitStarts":true,"osuBadHostCover":"","osuBadCover":""}"#
    );
}

#[test]
fn resolve_gallery_card_unifies_league_osu_plugin_and_review_disabled_contracts() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const leaguePresentation = {
                data_dragon: { version: "16.13.1" },
                gallery: {
                    summary: "player_summary_kda",
                    full_session_title: "summary",
                    card: {
                        title: "summary_for_full_session",
                        title_format: {
                            type: "player_summary_stats",
                            separator: " | ",
                            stats: [{ type: "kda" }, { type: "cs_per_min", label: "CS/min" }]
                        },
                        icon: {
                            type: "portrait",
                            source: "player_summary.champion_name",
                            label: "Champion",
                            asset_provider: "riot_data_dragon_champion_square",
                            asset_key_format: "data_dragon_champion"
                        }
                    }
                }
            };
            const leagueClip = {
                name: "session_01.mp4",
                markers: {
                    player_summary: {
                        champion_name: "Ahri",
                        kills: 5,
                        deaths: 1,
                        assists: 7,
                        creep_score: 180,
                        game_time_s: 1200
                    }
                }
            };
            const leagueSession = PlayerCore.resolveGalleryCard(
                leagueClip,
                "session",
                "May 1 · 12:00",
                leaguePresentation,
                { data_dragon: leaguePresentation.data_dragon }
            );
            const leagueReplay = PlayerCore.resolveGalleryCard(
                leagueClip,
                "replay",
                "May 1 · 12:00",
                leaguePresentation,
                { data_dragon: leaguePresentation.data_dragon }
            );

            const osuPresentation = {
                gallery: {
                    summary: "osu_set_plays",
                    full_session_title: "osu_session",
                    card: { title: "osu_session_summary" }
                }
            };
            const osuClip = {
                name: "osu_trim_01.mp4",
                markers: {
                    plays: [
                        { title: "Map A", passed: true, rank: "S", t_start_s: 1, t_end_s: 10 },
                        { title: "Map B", passed: false, rank: "F", t_start_s: 20, t_end_s: 30 }
                    ]
                }
            };
            const osuSession = PlayerCore.resolveGalleryCard(osuClip, "session", "May 1 · 12:00", osuPresentation);
            const osuTrim = PlayerCore.resolveGalleryCard(osuClip, "trim", "May 1 · 12:00", osuPresentation);

            const cs2Clip = {
                name: "cs2_01.mp4",
                plugin_summary: {
                    producer_id: "cs2",
                    game_key: "cs2",
                    game_name: "Counter-Strike 2",
                    partial: false,
                    marker_count: 4,
                    interval_count: 0,
                    card: {
                        title: "Mirage",
                        subtitle: "CT · 14-12",
                        stats: [{ label: "K/D/A", value: "18/4/3" }],
                        search_text: "de_mirage CT 3k"
                    },
                    facets: [{ key: "map", label: "Map", value: "de_mirage", value_label: "Mirage" }]
                }
            };
            const cs2Card = PlayerCore.resolveGalleryCard(cs2Clip, "replay", "May 1 · 12:00", null);
            const cs2Renamed = PlayerCore.resolveGalleryCard(
                { ...cs2Clip, title: "Clutch 3K" },
                "replay",
                "May 1 · 12:00",
                null
            );
            const cs2ReviewOff = PlayerCore.resolveGalleryCard(
                cs2Clip,
                "replay",
                "May 1 · 12:00",
                null,
                { reviewEnabled: false }
            );
            const partialCardless = PlayerCore.resolveGalleryCard(
                {
                    name: "cs2_trim.mp4",
                    plugin_summary: {
                        producer_id: "cs2",
                        game_key: "cs2",
                        game_name: "Counter-Strike 2",
                        partial: true,
                        marker_count: 0,
                        interval_count: 0,
                        card: null,
                        facets: []
                    }
                },
                "trim",
                "May 1 · 12:00",
                null
            );

            return {
                leagueSessionTitle: leagueSession.title,
                leagueSessionSource: leagueSession.titleSource,
                leagueSessionIconType: leagueSession.icon && leagueSession.icon.type,
                leagueReplayTitle: leagueReplay.title,
                leagueReplaySummary: leagueReplay.summary,
                osuSessionTitle: osuSession.title,
                osuSessionSummary: osuSession.summary,
                osuTrimTitle: osuTrim.title,
                osuTrimSource: osuTrim.titleSource,
                cs2Title: cs2Card.title,
                cs2Source: cs2Card.titleSource,
                cs2Subtitle: cs2Card.subtitle,
                cs2Summary: cs2Card.summary,
                cs2FacetCount: cs2Card.facets.length,
                cs2SearchText: cs2Card.searchText,
                cs2RenamedTitle: cs2Renamed.title,
                cs2RenamedSource: cs2Renamed.titleSource,
                cs2ReviewOffTitle: cs2ReviewOff.title,
                cs2ReviewOffSummary: cs2ReviewOff.summary,
                cs2ReviewOffFacets: cs2ReviewOff.facets.length,
                partialTitle: partialCardless.title,
                partialSummary: partialCardless.summary,
                partialFlag: partialCardless.partial
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"leagueSessionTitle":"5/1/7 | 9.0 CS/min","leagueSessionSource":"summary","leagueSessionIconType":"portrait","leagueReplayTitle":"May 1 · 12:00","leagueReplaySummary":"Ahri | 5/1/7","osuSessionTitle":"2 submitted plays","osuSessionSummary":"1 pass · 1 fail","osuTrimTitle":"osu_trim_01","osuTrimSource":"clip","cs2Title":"Mirage","cs2Source":"summary","cs2Subtitle":"CT · 14-12","cs2Summary":"CT · 14-12","cs2FacetCount":1,"cs2SearchText":"de_mirage CT 3k","cs2RenamedTitle":"Clutch 3K","cs2RenamedSource":"clip","cs2ReviewOffTitle":"May 1 · 12:00","cs2ReviewOffSummary":"","cs2ReviewOffFacets":0,"partialTitle":"cs2_trim","partialSummary":"Partial data","partialFlag":true}"#
    );
}

#[test]
fn plugin_review_intervals_preserve_has_end_active_highlight_and_open_end_export_semantics() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const intervals = PlayerCore.pluginReviewIntervals({
                intervals: [
                    { id: "closed-exp", t_start_s: 5, t_end_s: 35, title: "Round 1", exportable: true },
                    { id: "closed-noexp", t_start_s: 40, t_end_s: 50, title: "Round 2", exportable: false },
                    { id: "open-end", t_start_s: 52, t_end_s: null, title: "Round 3", exportable: true }
                ]
            }, 60);

            const closedActiveAt20 = PlayerCore.playActiveIndex(intervals, 20, -1, true);
            const openActiveAt55 = PlayerCore.playActiveIndex(intervals, 55, -1, true);
            const openActiveAtStart = PlayerCore.playActiveIndex(intervals, 52, -1, true);

            return {
                closedHasEnd: intervals[0].hasEnd,
                closedEnd: intervals[0].end,
                closedActiveAt20,
                closedExport: PlayerCore.playExportRange(intervals[0]),
                nonExpExport: PlayerCore.playExportRange(intervals[1]),
                openHasEnd: intervals[2].hasEnd,
                openEnd: intervals[2].end,
                openActiveAt55,
                openActiveAtStart,
                openExport: PlayerCore.playExportRange(intervals[2]),
                catPlugin: PlayerCore.markerCategoryFor({ pluginMarker: true, category: "objective", kind: "bomb_planted" }, null),
                catManifest: PlayerCore.markerCategoryFor({ kind: "FirstBrick" }, { marker_kinds: { FirstBrick: { category: "structure" } } })
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"closedHasEnd":true,"closedEnd":35,"closedActiveAt20":0,"closedExport":{"start":5,"end":35},"nonExpExport":null,"openHasEnd":false,"openEnd":52,"openActiveAt55":-1,"openActiveAtStart":2,"openExport":null,"catPlugin":"objective","catManifest":"structure"}"#
    );
}

#[test]
fn resolve_metadata_groups_unifies_legacy_league_and_plugin_v1_with_visibility_split() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const leaguePresentation = {
                data_dragon: { version: "16.13.1" },
                metadata_panel: {
                    enabled: true,
                    fields: [
                        {
                            type: "portrait",
                            source: "player_summary.champion_name",
                            label: "Champion",
                            asset_provider: "riot_data_dragon_champion_square",
                            asset_key_format: "data_dragon_champion"
                        },
                        {
                            type: "summoner_spells",
                            source: "player_summary.summoner_spells",
                            label: "Summoner spells",
                            asset_provider: "riot_data_dragon_summoner_spell"
                        },
                        { type: "kda", secondary: "kda_ratio" },
                        {
                            type: "item_build",
                            source: "player_summary.items",
                            label: "Build",
                            asset_provider: "riot_data_dragon_item",
                            max_items: 7
                        }
                    ]
                }
            };
            const leagueClip = {
                game: { id: "league_of_legends", name: "League of Legends" },
                markers: {
                    player_summary: {
                        champion_name: "Ahri",
                        kills: 11,
                        deaths: 2,
                        assists: 7,
                        summoner_spells: [
                            { name: "Ignite", asset_key: "SummonerDot" },
                            { name: "Flash", asset_key: "SummonerFlash" }
                        ],
                        items: [
                            { id: 1056, name: "Doran's Ring" },
                            { id: 3020, name: "Sorcerer's Shoes" }
                        ]
                    }
                }
            };
            const cs2Clip = {
                game: { id: "cs2", name: "Counter-Strike 2" },
                plugin_data_v1: {
                    producer_id: "uninstalled_cs2_plugin",
                    partial: true,
                    metadata_groups: [
                        {
                            kind: "portrait",
                            title: "Dain",
                            subtitle: "CT · Mirage",
                            stats: [{ label: "K/D/A", value: "21/14/5" }]
                        },
                        {
                            kind: "icon_strip",
                            title: "Loadout",
                            items: [{ label: "AK-47", value: "ak47" }]
                        },
                        {
                            kind: "key_values",
                            entries: [{ label: "Mode", value: "Premier" }]
                        }
                    ]
                }
            };

            const leagueGroups = PlayerCore.resolveMetadataGroups(leagueClip, leaguePresentation, {
                reviewEnabled: true,
                data_dragon: leaguePresentation.data_dragon
            });
            const cs2Uninstalled = PlayerCore.resolveMetadataGroups(cs2Clip, null, {
                reviewEnabled: true
            });
            const leagueDisabled = PlayerCore.resolveMetadataGroups(leagueClip, leaguePresentation, {
                reviewEnabled: false,
                data_dragon: leaguePresentation.data_dragon
            });
            const cs2Disabled = PlayerCore.resolveMetadataGroups(cs2Clip, null, {
                reviewEnabled: false
            });
            const cs2GroupMode = PlayerCore.resolveMetadataGroups(cs2Clip, null, {
                reviewEnabled: true,
                groupMode: true
            });

            return {
                leagueTypes: leagueGroups.map((g) => g.type),
                leagueLayouts: leagueGroups.filter((g) => g.type === "icon_strip").map((g) => g.layout),
                leagueKda: leagueGroups.find((g) => g.type === "stats")?.items[0],
                cs2Types: cs2Uninstalled.map((g) => g.type),
                cs2PortraitSecondary: cs2Uninstalled.find((g) => g.type === "portrait")?.secondary,
                cs2Stats: cs2Uninstalled.find((g) => g.type === "stats")?.items,
                cs2KeyValues: cs2Uninstalled.find((g) => g.type === "key_values")?.items,
                leagueDisabledLen: leagueDisabled.length,
                cs2DisabledLen: cs2Disabled.length,
                cs2GroupModeLen: cs2GroupMode.length
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"leagueTypes":["portrait","icon_strip","stats","icon_strip"],"leagueLayouts":["stack","row"],"leagueKda":{"label":"","value":"11/2/7","secondary":"9.00 KDA"},"cs2Types":["partial_notice","portrait","stats","icon_strip","key_values"],"cs2PortraitSecondary":"CT · Mirage","cs2Stats":[{"label":"K/D/A","value":"21/14/5"}],"cs2KeyValues":[{"label":"Mode","value":"Premier"}],"leagueDisabledLen":0,"cs2DisabledLen":0,"cs2GroupModeLen":0}"#
    );
}

#[test]
fn resolve_review_rail_unifies_group_events_and_intervals_with_parity_and_visibility() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const leaguePresentation = {
                data_dragon: { version: "16.13.1" },
                marker_kinds: {
                    ChampionAssist: { category: "assist", rail: { layout: "duel", allegiance: "friendly" } },
                    TurretKilled: { category: "structure", rail: { layout: "actor_event", allegiance: "actor_team" } }
                },
                event_rail: {
                    enabled: true,
                    title: "Match events",
                    icons: {
                        ChampionAssist: "assets/markers/assist.png",
                        TurretKilled: "assets/event-rail/turret.png"
                    },
                    actor_icons: [
                        { prefix: "Minion_T200", name: "Minion", asset: "assets/event-rail/minion-200.png" }
                    ]
                }
            };
            const leagueClip = {
                duration_s: 60,
                game: { id: "league_of_legends", name: "League of Legends" },
                markers: {
                    player_summary: {
                        player_name: "Dain",
                        champion_name: "Ahri",
                        team: "ORDER",
                        participants: [
                            { player_name: "Dain", champion_name: "Ahri", team: "ORDER" },
                            { player_name: "Ally", champion_name: "LeeSin", team: "ORDER" },
                            { player_name: "Enemy", champion_name: "Yasuo", team: "CHAOS" }
                        ]
                    },
                    markers: [
                        { t_s: 12, kind: "ChampionAssist", actor: "Ally", victim: "Enemy", assisters: ["Dain"], involves_local_player: true },
                        { t_s: 28, kind: "TurretKilled", actor: "Minion_T200LS29N0" }
                    ]
                }
            };
            const osuPresentation = {
                play_rail: { enabled: true, title: "Set plays" }
            };
            const osuClip = {
                duration_s: 120,
                game: { id: "osu", name: "osu!" },
                markers: {
                    plays: [
                        {
                            external_id: "p1",
                            t_start_s: 10,
                            t_end_s: 70,
                            artist: "Camellia",
                            title: "Exit This Earth's Atomosphere",
                            difficulty: "Expert",
                            mods: ["CL", "NOMOD"],
                            star_rating: 6.42,
                            beatmapset_id: 12345,
                            passed: true,
                            rank: "S",
                            accuracy: 0.9875,
                            pp: 312.4
                        },
                        {
                            external_id: "p2",
                            t_start_s: 75,
                            t_end_s: null,
                            artist: "xi",
                            title: "Freedom Dive",
                            difficulty: "FOUR DIMENSIONS",
                            mods: ["HD", "DT"],
                            passed: false,
                            incomplete: true
                        }
                    ]
                }
            };
            const osuEmptyClip = {
                duration_s: 60,
                game: { id: "osu", name: "osu!" },
                markers: { plays: [] }
            };
            const cs2IntervalOnly = {
                duration_s: 90,
                game: { id: "cs2", name: "Counter-Strike 2" },
                plugin_data_v1: {
                    producer_id: "uninstalled_cs2_plugin",
                    intervals: [
                        {
                            id: "r1",
                            t_start_s: 5,
                            t_end_s: 40,
                            title: "Round 1",
                            subtitle: "CT win",
                            stats: [{ label: "Kills", value: "3" }],
                            url: "https://example.com/r/1",
                            exportable: true
                        },
                        {
                            id: "r2",
                            t_start_s: 45,
                            t_end_s: null,
                            title: "Round 2",
                            url: "javascript:alert(1)",
                            exportable: true
                        }
                    ]
                }
            };
            const cs2EventsClip = {
                duration_s: 60,
                game: { id: "cs2", name: "Counter-Strike 2" },
                plugin_data_v1: {
                    producer_id: "cs2",
                    kinds: { player_kill: { category: "kill", label: "Kill", glyph: "crosshair" } },
                    markers: [
                        { id: "k1", t_s: 15, kind: "player_kill", actor: "Dain", target: "Enemy", badges: ["HS"], allegiance: "friendly" }
                    ],
                    intervals: [{ id: "r1", t_start_s: 0, t_end_s: 55, title: "Round 1" }]
                }
            };

            const groupOverridesLeague = PlayerCore.resolveReviewRail(leagueClip, {
                activeGroup: { name: "Highlights", members: [{ path: "C:/a.mp4" }, { path: "C:/b.mp4" }] },
                reviewEnabled: true,
                presentation: leaguePresentation
            });
            const leagueEvents = PlayerCore.resolveReviewRail(leagueClip, {
                reviewEnabled: true,
                presentation: leaguePresentation
            });
            const leagueRailOff = PlayerCore.resolveReviewRail(leagueClip, {
                reviewEnabled: true,
                reviewSettings: { enabled: true, match_events: { enabled: false }, timeline_markers: { enabled: true } },
                presentation: leaguePresentation
            });
            const osuPlays = PlayerCore.resolveReviewRail(osuClip, {
                reviewEnabled: true,
                presentation: osuPresentation
            });
            const osuEmpty = PlayerCore.resolveReviewRail(osuEmptyClip, {
                reviewEnabled: true,
                presentation: osuPresentation
            });
            const cs2Intervals = PlayerCore.resolveReviewRail(cs2IntervalOnly, {
                reviewEnabled: true,
                presentation: null
            });
            const cs2IntervalsDisabled = PlayerCore.resolveReviewRail(cs2IntervalOnly, {
                reviewEnabled: false,
                presentation: null
            });
            const cs2Events = PlayerCore.resolveReviewRail(cs2EventsClip, {
                reviewEnabled: true,
                presentation: null
            });

            return {
                groupMode: groupOverridesLeague.mode,
                groupTitle: groupOverridesLeague.title,
                groupSummary: groupOverridesLeague.summary,
                leagueMode: leagueEvents.mode,
                leagueAssistLayout: leagueEvents.items[0].view.layout,
                leagueAssistAllegiance: leagueEvents.items[0].view.allegiance,
                leagueMinionLayout: leagueEvents.items[1].view.layout,
                leagueMinionActor: leagueEvents.items[1].view.actor && leagueEvents.items[1].view.actor.name,
                leagueMinionIcon: leagueEvents.items[1].view.icon,
                leagueRailOffMode: leagueRailOff.mode,
                osuMode: osuPlays.mode,
                osuTitle: osuPlays.title,
                osuSummary: osuPlays.summary,
                osuFirstDiff: osuPlays.items[0].difficulty,
                osuFirstMods: osuPlays.items[0].mods,
                osuFirstStars: osuPlays.items[0].starRating,
                osuFirstExport: osuPlays.items[0].exportRange,
                osuSecondMods: osuPlays.items[1].mods,
                osuSecondExport: osuPlays.items[1].exportRange,
                osuEmptyMode: osuEmpty.mode,
                cs2IntervalMode: cs2Intervals.mode,
                cs2IntervalTitle: cs2Intervals.title,
                cs2IntervalSummary: cs2Intervals.summary,
                cs2Interval0Meta: cs2Intervals.items[0].meta,
                cs2Interval0Url: cs2Intervals.items[0].url,
                cs2Interval0Export: cs2Intervals.items[0].exportRange,
                cs2Interval1Url: cs2Intervals.items[1].url,
                cs2Interval1Export: cs2Intervals.items[1].exportRange,
                cs2DisabledMode: cs2IntervalsDisabled.mode,
                cs2EventMode: cs2Events.mode,
                cs2EventText: cs2Events.items[0].view.text
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"groupMode":"group","groupTitle":"Highlights","groupSummary":"2 clips · drag to reorder","leagueMode":"events","leagueAssistLayout":"duel","leagueAssistAllegiance":"friendly","leagueMinionLayout":"actor_event","leagueMinionActor":"Minion","leagueMinionIcon":"assets/event-rail/turret.png","leagueRailOffMode":"none","osuMode":"intervals","osuTitle":"Set plays","osuSummary":"2 submitted plays","osuFirstDiff":"Expert","osuFirstMods":"","osuFirstStars":"6.42★","osuFirstExport":{"start":10,"end":70},"osuSecondMods":"+HDDT","osuSecondExport":null,"osuEmptyMode":"none","cs2IntervalMode":"intervals","cs2IntervalTitle":"Intervals","cs2IntervalSummary":"2 intervals","cs2Interval0Meta":"CT win · Kills: 3","cs2Interval0Url":"https://example.com/r/1","cs2Interval0Export":{"start":5,"end":40},"cs2Interval1Url":"","cs2Interval1Export":null,"cs2DisabledMode":"none","cs2EventMode":"events","cs2EventText":"Kill · HS · Dain → Enemy"}"#
    );
}

#[test]
fn producer_id_isolates_uninstalled_producer_from_installed_same_game_and_preserves_bookmarks() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
        var currentClip = null;
        var normalizeGameReviewSettings = PlayerCore.normalizeGameReviewSettings;
        var gamePlugins = [
            { id: "cs2", name: "Counter-Strike 2", presentation: { event_rail: { enabled: true, title: "CS2 events" } } }
        ];
        var gamePluginSettings = {
            cs2: { enabled: true, review: { enabled: false } }
        };
        function customGameForRecordedGame() { return null; }
    "#)).unwrap();
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let app_core = fs::read_to_string(ui.join("app-core.js")).unwrap();
    let start = app_core.find("function rawClipMarkers(").unwrap();
    let end = app_core.find("function clipAudioTracks(").unwrap();
    ctx.eval(Source::from_bytes(&app_core[start..end])).unwrap();
    let library = fs::read_to_string(ui.join("library.js")).unwrap();
    let lstart = library.find("function pluginForGameId(").unwrap();
    let lend = library.find("function markerDisplayLabel(").unwrap();
    ctx.eval(Source::from_bytes(&library[lstart..lend])).unwrap();

    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const installedDisabledClip = {
                game: { id: "cs2", name: "Counter-Strike 2" },
                plugin_summary: { producer_id: "cs2", game_key: "cs2", marker_count: 3 },
                markers: { bookmarks: [{ t_s: 12 }] },
                plugin_data_v1: {
                    producer_id: "cs2",
                    kinds: { kill: { category: "kill", label: "Kill" } },
                    markers: [{ id: "k1", t_s: 5, kind: "kill" }]
                }
            };
            const uninstalledSameGameClip = {
                game: { id: "cs2", name: "Counter-Strike 2" },
                plugin_summary: { producer_id: "uninstalled_cs2_plugin", game_key: "cs2", marker_count: 1 },
                plugin_data_v1: {
                    producer_id: "uninstalled_cs2_plugin",
                    kinds: { kill: { category: "kill", label: "Kill" } },
                    markers: [{ id: "k1", t_s: 8, kind: "kill" }]
                }
            };
            const unknownGameClip = {
                game: { id: "custom_arena", name: "Custom Arena" },
                plugin_summary: { producer_id: "custom_arena_plugin", game_key: "custom_arena", marker_count: 2 }
            };
            return {
                installedReviewEnabled: gameReviewEnabledForClip(installedDisabledClip),
                installedHasPresentation: Boolean(pluginPresentationForClip(installedDisabledClip)),
                installedMarkersKinds: clipMarkers(installedDisabledClip).map((m) => m.kind),
                installedMatchEventsLen: clipMatchEventMarkers(installedDisabledClip).length,
                uninstalledReviewEnabled: gameReviewEnabledForClip(uninstalledSameGameClip),
                uninstalledPresentation: pluginPresentationForClip(uninstalledSameGameClip),
                uninstalledMarkersLen: clipMarkers(uninstalledSameGameClip).length,
                uninstalledMatchEventsLen: clipMatchEventMarkers(uninstalledSameGameClip).length,
                unknownReviewEnabled: gameReviewEnabledForClip(unknownGameClip),
                unknownPresentation: pluginPresentationForClip(unknownGameClip),
                unknownMarkerCount: clipMarkerCount(unknownGameClip)
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"installedReviewEnabled":false,"installedHasPresentation":true,"installedMarkersKinds":["Bookmark"],"installedMatchEventsLen":0,"uninstalledReviewEnabled":true,"uninstalledPresentation":null,"uninstalledMarkersLen":1,"uninstalledMatchEventsLen":1,"unknownReviewEnabled":true,"unknownPresentation":null,"unknownMarkerCount":2}"#
    );

    // Mixed standalone clip with both legacy League local ChampionKill and CS2 plugin_data_v1:
    // v1 markers/intervals take precedence over legacy markers in both accessors and resolveReviewRail.
    let mixed_res = eval_json(
        &mut ctx,
        r#"(() => {
            gamePluginSettings.cs2 = { enabled: true, review: { enabled: true } };
            gamePluginSettings.league_of_legends = {
                enabled: true,
                review: { enabled: true, match_events: { enabled: false } }
            };
            const mixedEventsClip = {
                duration_s: 60,
                game: { id: "cs2", name: "Counter-Strike 2" },
                markers: {
                    markers: [{ t_s: 5, kind: "ChampionKill", actor: "Dain", victim: "Enemy", involves_local_player: true }],
                    bookmarks: [{ t_s: 20 }]
                },
                plugin_data_v1: {
                    producer_id: "cs2",
                    kinds: { bomb_planted: { category: "objective", label: "Bomb Planted" } },
                    markers: [{ id: "b1", t_s: 15, kind: "bomb_planted", allegiance: "enemy" }]
                }
            };
            const mixedIntervalClip = {
                duration_s: 60,
                game: { id: "cs2", name: "Counter-Strike 2" },
                markers: {
                    markers: [{ t_s: 5, kind: "ChampionKill", actor: "Dain", victim: "Enemy", involves_local_player: true }]
                },
                plugin_data_v1: {
                    producer_id: "cs2",
                    intervals: [{ id: "r1", t_start_s: 10, t_end_s: 50, title: "Round 1", exportable: true }]
                }
            };
            const accessorMatchKinds = clipMatchEventMarkers(mixedEventsClip).map((m) => m.kind);
            const accessorTimelineKinds = clipMarkers(mixedEventsClip).map((m) => m.kind);
            const railWithAccessor = PlayerCore.resolveReviewRail(mixedEventsClip, {
                reviewEnabled: gameReviewEnabledForClip(mixedEventsClip),
                reviewSettings: gameReviewSettingsForClip(mixedEventsClip),
                presentation: pluginPresentationForClip(mixedEventsClip),
                markers: clipMatchEventMarkers(mixedEventsClip)
            });
            const railPure = PlayerCore.resolveReviewRail(mixedEventsClip, {
                reviewEnabled: true,
                presentation: pluginPresentationForClip(mixedEventsClip)
            });
            const intervalRailWithAccessor = PlayerCore.resolveReviewRail(mixedIntervalClip, {
                reviewEnabled: gameReviewEnabledForClip(mixedIntervalClip),
                reviewSettings: gameReviewSettingsForClip(mixedIntervalClip),
                presentation: pluginPresentationForClip(mixedIntervalClip),
                markers: clipMatchEventMarkers(mixedIntervalClip)
            });
            const intervalRailPure = PlayerCore.resolveReviewRail(mixedIntervalClip, {
                reviewEnabled: true,
                presentation: pluginPresentationForClip(mixedIntervalClip)
            });
            return {
                accessorMatchKinds,
                accessorTimelineKinds,
                railWithAccessorKinds: railWithAccessor.items.map((it) => it.marker.kind),
                railPureKinds: railPure.items.map((it) => it.marker.kind),
                intervalRailAccessorMode: intervalRailWithAccessor.mode,
                intervalRailPureMode: intervalRailPure.mode
            };
        })()"#,
    );
    assert_eq!(
        mixed_res,
        r#"{"accessorMatchKinds":["bomb_planted"],"accessorTimelineKinds":["bomb_planted","Bookmark"],"railWithAccessorKinds":["bomb_planted"],"railPureKinds":["bomb_planted"],"intervalRailAccessorMode":"intervals","intervalRailPureMode":"intervals"}"#
    );
}

#[test]
fn m4_image_proxy_url_mask_sink_propagation_and_catalog_mode_rules() {
    let mut ctx = player_core_context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const validFetch = PlayerCore.imageProxyUrl("https://cdn.example.com/a/b.png", "fetch", "acme_fps");
            const validCache = PlayerCore.imageProxyUrl("https://cdn.example.com/a/b.png", "cache", "acme_fps");
            const badMode = PlayerCore.imageProxyUrl("https://cdn.example.com/a/b.png", "auto", "acme_fps");
            const badScope = PlayerCore.imageProxyUrl("https://cdn.example.com/a/b.png", "fetch", "../evil");
            const badHttp = PlayerCore.imageProxyUrl("http://cdn.example.com/a/b.png", "fetch", "acme_fps");
            const badProxyScheme = PlayerCore.imageProxyUrl("clipline-img://localhost/img?scope=a&mode=fetch&url=x", "fetch", "acme_fps");
            const badProxyHost = PlayerCore.imageProxyUrl("http://clipline-img.localhost/img?scope=a&mode=fetch&url=x", "fetch", "acme_fps");
            const badJs = PlayerCore.imageProxyUrl("javascript:alert(1)", "fetch", "acme_fps");

            const fetchProxy = (u) => PlayerCore.imageProxyUrl(u, "fetch", "acme_fps");
            const cacheProxy = (u) => PlayerCore.imageProxyUrl(u, "cache", "acme_fps");
            const evilProxy = () => "javascript:alert(1)";
            const passthroughProxy = (u) => u;

            // Mask sink: allows remote https ONLY via host proxyUrl, still rejects raw https, raw proxy URLs, and non-proxy returns.
            const maskWithProxy = PlayerCore.resolveImageRef("https://cdn.example.com/pin.png", { sink: "mask", proxyUrl: fetchProxy });
            const maskWithoutProxy = PlayerCore.resolveImageRef("https://cdn.example.com/pin.png", { sink: "mask" });
            const maskRawProxyInput = PlayerCore.resolveImageRef(validFetch, { sink: "mask", proxyUrl: fetchProxy });
            const maskEvilProxy = PlayerCore.resolveImageRef("https://cdn.example.com/pin.png", { sink: "mask", proxyUrl: evilProxy });
            const maskPassthroughProxy = PlayerCore.resolveImageRef("https://cdn.example.com/pin.png", { sink: "mask", proxyUrl: passthroughProxy });

            // Propagation through galleryCardIcon type="asset" (closing raw URL bypass) + pluginSummaryCardPreview + resolveGalleryCard.
            const assetGalleryCard = PlayerCore.resolveGalleryCard(
                { name: "clip.mp4", game: { id: "acme_fps" } },
                "replay",
                "Replay",
                { gallery: { card: { icon: { type: "asset", src: "https://cdn.example.com/badge.png", label: "Badge" } } } },
                { proxyUrl: cacheProxy }
            );
            const assetGalleryCardJs = PlayerCore.resolveGalleryCard(
                { name: "clip.mp4", game: { id: "acme_fps" } },
                "replay",
                "Replay",
                { gallery: { card: { icon: { type: "asset", src: "javascript:alert(1)", label: "Bad" } } } },
                { proxyUrl: cacheProxy }
            );
            const pluginClip = {
                name: "cs_clip.mp4",
                duration_s: 120,
                plugin_summary: {
                    producer_id: "acme_fps",
                    game_name: "Acme FPS",
                    card: { title: "16-12", icon_ref: "https://cdn.example.com/card.png", search_text: "dust2 clutch" }
                },
                plugin_data_v1: {
                    producer_id: "acme_fps",
                    kinds: {
                        ace: { category: "spree", label: "Ace", glyph: "★", icon_ref: "https://cdn.example.com/ace.png" },
                        spoof: { category: "info", label: "Spoof", glyph: "!", icon_ref: validFetch }
                    },
                    markers: [
                        { id: "m1", t_s: 10, kind: "ace" },
                        { id: "m2", t_s: 20, kind: "spoof" }
                    ],
                    intervals: [
                        { id: "r1", t_start_s: 5, t_end_s: 45, title: "Round 1", image_ref: "https://cdn.example.com/map.png" }
                    ],
                    metadata_groups: [
                        { kind: "portrait", title: "Striker", image_ref: "https://cdn.example.com/agent.png" },
                        { kind: "icon_strip", title: "Loadout", items: [{ label: "Rifle", value: "ak", icon_ref: "https://cdn.example.com/rifle.png" }] }
                    ]
                }
            };
            const pluginGalleryCard = PlayerCore.resolveGalleryCard(pluginClip, "replay", "Replay", null, { proxyUrl: cacheProxy });
            const pluginMarkersProxied = PlayerCore.pluginReviewMarkers(pluginClip.plugin_data_v1, { proxyUrl: fetchProxy });
            const pluginIntervalsProxied = PlayerCore.pluginReviewIntervals(pluginClip.plugin_data_v1, 120, { proxyUrl: fetchProxy });
            const pluginMetaFieldsProxied = PlayerCore.pluginMetadataFields(pluginClip.plugin_data_v1, { proxyUrl: fetchProxy });
            const resolvedMetaGroups = PlayerCore.resolveMetadataGroups(pluginClip, null, { proxyUrl: fetchProxy });
            const intervalOnlyClip = {
                ...pluginClip,
                plugin_data_v1: {
                    producer_id: "acme_fps",
                    intervals: pluginClip.plugin_data_v1.intervals
                }
            };
            const resolvedIntervalRail = PlayerCore.resolveReviewRail(intervalOnlyClip, { proxyUrl: fetchProxy });

            // Event rail icons + actor_icons route remote https URLs through proxyUrl and reject unsafe schemes.
            const remoteEventRailPresentation = {
                marker_kinds: {
                    BossKill: {
                        category: "objective",
                        label: "Boss",
                        rail: { layout: "actor_event", allegiance: "enemy" }
                    }
                },
                event_rail: {
                    enabled: true,
                    icons: { BossKill: "https://assets.ppy.sh/icons/boss.png" },
                    actor_icons: [
                        { match: "BossUnit", name: "Boss", asset: "https://assets.ppy.sh/icons/actor.png" },
                        { match: "BadUnit", name: "Bad", asset: "javascript:alert(1)" }
                    ]
                }
            };
            const remoteEventRailItem = PlayerCore.gameEventRailItem(
                { t_s: 12, kind: "BossKill", actor: "BossUnit" },
                null,
                remoteEventRailPresentation,
                { proxyUrl: fetchProxy }
            );
            const badActorRailItem = PlayerCore.gameEventRailItem(
                { t_s: 15, kind: "BossKill", actor: "BadUnit" },
                null,
                remoteEventRailPresentation,
                { proxyUrl: fetchProxy }
            );

            // Catalog membership mode rules (never relies on plugin_presentation === null!).
            const catalog = [
                { id: "acme_fps", presentation: null },
                { id: "cs2", presentation: { gallery: {} } }
            ];
            const galleryModeInstalled = PlayerCore.clipImageProxyMode(pluginClip, "gallery", catalog);
            const reviewModeInstalledNullPres = PlayerCore.clipImageProxyMode(pluginClip, "review", catalog);
            const uninstalledClip = { plugin_data_v1: { producer_id: "retired_mod" } };
            const reviewModeUninstalled = PlayerCore.clipImageProxyMode(uninstalledClip, "review", catalog);
            const galleryModeLeague = PlayerCore.clipImageProxyMode({ game: { id: "league_of_legends" } }, "gallery", []);
            const reviewModeLeague = PlayerCore.clipImageProxyMode({ game: { id: "league_of_legends" } }, "review", []);
            const reviewModeOsu = PlayerCore.clipImageProxyMode({ game: { id: "osu" } }, "review", []);
            // A local plugin named "league" MUST stay scoped to "league", never aliased onto native "league_of_legends".
            const localLeagueClip = { game: { id: "league" }, plugin_data_v1: { producer_id: "league" } };
            const localLeagueScope = PlayerCore.clipImageScope(localLeagueClip);
            const localLeagueUninstalledMode = PlayerCore.clipImageProxyMode(localLeagueClip, "review", []);
            const localLeagueProxyUrl = PlayerCore.clipImageProxy(localLeagueClip, "review", [{ id: "league", presentation: null }])("https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Ahri.png");

            return {
                validFetch,
                validCache,
                badMode,
                badScope,
                badHttp,
                badProxyScheme,
                badProxyHost,
                badJs,
                maskWithProxy,
                maskWithoutProxy,
                maskRawProxyInput,
                maskEvilProxy,
                maskPassthroughProxy,
                assetGalleryUrl: assetGalleryCard.icon && assetGalleryCard.icon.url,
                assetGalleryCardJsIcon: assetGalleryCardJs.icon || null,
                pluginCardUrl: pluginGalleryCard.icon && pluginGalleryCard.icon.url,
                pluginMarkerAceIcon: pluginMarkersProxied[0].icon,
                pluginMarkerSpoofIcon: pluginMarkersProxied[1].icon,
                pluginIntervalImg: pluginIntervalsProxied[0].imageUrl,
                pluginMetaPortrait: pluginMetaFieldsProxied[0].asset,
                pluginMetaStripItem: pluginMetaFieldsProxied[1].items[0].asset,
                resolvedMetaPortrait: resolvedMetaGroups[0].asset,
                resolvedMetaStripItem: resolvedMetaGroups[1].items[0].asset,
                resolvedIntervalCover: resolvedIntervalRail.items[0].coverUrl,
                remoteEventRailIcon: remoteEventRailItem.icon,
                remoteEventRailActorAsset: remoteEventRailItem.actor && remoteEventRailItem.actor.asset,
                badActorRailSlot: badActorRailItem.actor || null,
                galleryModeInstalled,
                reviewModeInstalledNullPres,
                reviewModeUninstalled,
                galleryModeLeague,
                reviewModeLeague,
                reviewModeOsu,
                localLeagueScope,
                localLeagueUninstalledMode,
                localLeagueProxyUrl
            };
        })()"#,
    );
    let v: serde_json::Value = serde_json::from_str(&res).expect("parse json");
    assert_eq!(
        v["validFetch"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fa%2Fb.png"
    );
    assert_eq!(
        v["validCache"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Fa%2Fb.png"
    );
    for key in ["badMode", "badScope", "badHttp", "badProxyScheme", "badProxyHost", "badJs", "maskWithoutProxy", "maskRawProxyInput", "maskEvilProxy", "maskPassthroughProxy", "pluginMarkerSpoofIcon"] {
        assert_eq!(v[key], "", "expected empty string for {key}");
    }
    assert_eq!(v["assetGalleryCardJsIcon"], serde_json::Value::Null);
    assert_eq!(
        v["maskWithProxy"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fpin.png"
    );
    assert_eq!(
        v["assetGalleryUrl"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Fbadge.png"
    );
    assert_eq!(
        v["pluginCardUrl"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Fcard.png"
    );
    assert_eq!(
        v["pluginMarkerAceIcon"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Face.png"
    );
    assert_eq!(
        v["pluginIntervalImg"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fmap.png"
    );
    assert_eq!(
        v["pluginMetaPortrait"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fagent.png"
    );
    assert_eq!(
        v["pluginMetaStripItem"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Frifle.png"
    );
    assert_eq!(v["resolvedMetaPortrait"], v["pluginMetaPortrait"]);
    assert_eq!(v["resolvedMetaStripItem"], v["pluginMetaStripItem"]);
    assert_eq!(v["resolvedIntervalCover"], v["pluginIntervalImg"]);
    assert_eq!(
        v["remoteEventRailIcon"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Ficons%2Fboss.png"
    );
    assert_eq!(
        v["remoteEventRailActorAsset"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Ficons%2Factor.png"
    );
    assert_eq!(v["badActorRailSlot"], serde_json::Value::Null);
    assert_eq!(v["galleryModeInstalled"], "cache");
    assert_eq!(v["reviewModeInstalledNullPres"], "fetch");
    assert_eq!(v["reviewModeUninstalled"], "cache");
    assert_eq!(v["galleryModeLeague"], "cache");
    assert_eq!(v["reviewModeLeague"], "fetch");
    assert_eq!(v["reviewModeOsu"], "fetch");
    assert_eq!(v["localLeagueScope"], "league");
    assert_eq!(v["localLeagueUninstalledMode"], "cache");
    assert_eq!(
        v["localLeagueProxyUrl"],
        "http://clipline-img.localhost/img?scope=league&mode=fetch&url=https%3A%2F%2Fddragon.leagueoflegends.com%2Fcdn%2F16.13.1%2Fimg%2Fchampion%2FAhri.png"
    );
}

#[test]
fn trim_entry_range_wraps_the_nearest_marker_and_never_defaults_to_the_whole_clip() {
    let mut ctx = player_core_context();
    fn range(ctx: &mut Context, args: &str) -> String {
        eval_json(ctx, &format!("PlayerCore.trimEntryRange({args})"))
    }

    // A marker inside reach: 8 s before, 4 s after.
    assert_eq!(
        range(&mut ctx, "{duration: 120, playhead: 52, markers: [{t_s: 50}, {t_s: 90}]}"),
        r#"{"start":42,"end":54,"source":"marker"}"#
    );
    // The active (selected) marker wins over the nearer one.
    assert_eq!(
        range(&mut ctx, "{duration: 120, playhead: 52, markers: [{t_s: 50}, {t_s: 90}], activeMarkerS: 90}"),
        r#"{"start":82,"end":94,"source":"marker"}"#
    );
    // Near the start the window slides instead of shrinking.
    assert_eq!(
        range(&mut ctx, "{duration: 30, playhead: 0, markers: [{t_s: 1.5}]}"),
        r#"{"start":0,"end":12,"source":"marker"}"#
    );
    // Near the end the window slides back.
    assert_eq!(
        range(&mut ctx, "{duration: 30, playhead: 29, markers: [{t_s: 28.4}]}"),
        r#"{"start":18,"end":30,"source":"marker"}"#
    );
    // A 30 s clip is never offered whole.
    assert_eq!(
        range(&mut ctx, "{duration: 30, playhead: 20, markers: [{t_s: 20}, {t_s: 20}]}"),
        r#"{"start":12,"end":24,"source":"marker"}"#
    );
    // No marker within reach: the playhead, 10 s either side.
    assert_eq!(
        range(&mut ctx, "{duration: 900, playhead: 400, markers: [{t_s: 20}]}"),
        r#"{"start":390,"end":410,"source":"playhead"}"#
    );
    assert_eq!(
        range(&mut ctx, "{duration: 900, playhead: 3, markers: []}"),
        r#"{"start":0,"end":20,"source":"playhead"}"#
    );
    assert_eq!(
        range(&mut ctx, "{duration: 900, playhead: 898, markers: null}"),
        r#"{"start":880,"end":900,"source":"playhead"}"#
    );
    // Clips shorter than the window are the whole clip; nothing to trim from.
    assert_eq!(
        range(&mut ctx, "{duration: 6, playhead: 3, markers: [{t_s: 3}]}"),
        r#"{"start":0,"end":6,"source":"marker"}"#
    );
    assert_eq!(
        range(&mut ctx, "{duration: 0, playhead: 0, markers: []}"),
        r#"{"start":0,"end":0,"source":"playhead"}"#
    );
    // Junk input degrades to the playhead rule rather than NaN.
    assert_eq!(
        range(&mut ctx, "{duration: 100, playhead: NaN, markers: [{t_s: NaN}, null, {}]}"),
        r#"{"start":0,"end":20,"source":"playhead"}"#
    );
}

#[test]
fn trim_entry_range_keeps_a_range_the_user_already_made() {
    let mut ctx = player_core_context();
    fn range(ctx: &mut Context, args: &str) -> String {
        eval_json(ctx, &format!("PlayerCore.trimEntryRange({args})"))
    }
    assert_eq!(
        range(&mut ctx, "{duration: 120, playhead: 5, markers: [{t_s: 5}], remembered: {start: 61.5, end: 70}}"),
        r#"{"start":61.5,"end":70,"source":"remembered"}"#
    );
    // A remembered range is re-clamped if the duration shrank under it.
    assert_eq!(
        range(&mut ctx, "{duration: 65, playhead: 5, markers: [], remembered: {start: 61.5, end: 70}}"),
        r#"{"start":61.5,"end":65,"source":"remembered"}"#
    );
    // An unusable one is ignored.
    assert_eq!(
        range(&mut ctx, "{duration: 120, playhead: 50, markers: [], remembered: {start: 40, end: 40}}"),
        r#"{"start":40,"end":60,"source":"playhead"}"#
    );
    assert_eq!(
        range(&mut ctx, "{duration: 120, playhead: 50, markers: [], remembered: {start: NaN, end: 9}}"),
        r#"{"start":40,"end":60,"source":"playhead"}"#
    );
}

#[test]
fn trim_entry_range_keeps_minimum_length_ranges_at_the_clip_end_and_through_float_rounding() {
    let mut ctx = player_core_context();
    fn range(ctx: &mut Context, args: &str) -> String {
        eval_json(ctx, &format!("PlayerCore.trimEntryRange({args})"))
    }
    // The smallest legal range flush with the end of the clip (29.9 is not < 29.9).
    assert_eq!(
        range(&mut ctx, "{duration: 30, playhead: 5, markers: [], remembered: {start: 29.9, end: 30}}"),
        r#"{"start":29.9,"end":30,"source":"remembered"}"#
    );
    // 1.2 - 1.1 is 0.0999999999999999 in floats; it is still a 0.1 s range.
    assert_eq!(
        range(&mut ctx, "{duration: 30, playhead: 5, markers: [], remembered: {start: 1.1, end: 1.2}}"),
        r#"{"start":1.1,"end":1.2,"source":"remembered"}"#
    );
    // Genuinely too short, or starting at/after the end, is still ignored.
    assert_eq!(
        range(&mut ctx, "{duration: 30, playhead: 5, markers: [], remembered: {start: 1, end: 1.05}}"),
        r#"{"start":0,"end":20,"source":"playhead"}"#
    );
    assert_eq!(
        range(&mut ctx, "{duration: 30, playhead: 5, markers: [], remembered: {start: 30, end: 31}}"),
        r#"{"start":0,"end":20,"source":"playhead"}"#
    );
    // Non-finite durations are not a clip.
    assert_eq!(
        range(&mut ctx, "{duration: Infinity, playhead: 5, markers: []}"),
        r#"{"start":0,"end":0,"source":"playhead"}"#
    );
}

#[test]
fn trim_entry_with_bound_frames_from_the_playhead_then_applies_the_bound() {
    let mut ctx = player_core_context();
    fn entry(ctx: &mut Context, args: &str) -> String {
        eval_json(ctx, &format!("PlayerCore.trimEntryWithBound({args})"))
    }
    // A remembered range far from the playhead must not be restored: I at 80 s
    // starts a window at the playhead, not a 0.1 s sliver at the clip end of an
    // off-screen range.
    assert_eq!(
        entry(&mut ctx, "{bound: 'in', duration: 120, playhead: 80, remembered: {start: 10, end: 20}}"),
        r#"{"start":80,"end":90,"source":"playhead"}"#
    );
    assert_eq!(
        entry(&mut ctx, "{bound: 'out', duration: 120, playhead: 80, remembered: {start: 10, end: 20}}"),
        r#"{"start":70,"end":80,"source":"playhead"}"#
    );
    // Inside the remembered range the user's selection is kept and only the bound moves.
    assert_eq!(
        entry(&mut ctx, "{bound: 'in', duration: 120, playhead: 15, remembered: {start: 10, end: 20}}"),
        r#"{"start":15,"end":20,"source":"remembered"}"#
    );
    assert_eq!(
        entry(&mut ctx, "{bound: 'out', duration: 120, playhead: 15, remembered: {start: 10, end: 20}}"),
        r#"{"start":10,"end":15,"source":"remembered"}"#
    );
    // No memory: the playhead window with the bound applied, clamped to the clip.
    assert_eq!(
        entry(&mut ctx, "{bound: 'in', duration: 120, playhead: 119, remembered: null}"),
        r#"{"start":119,"end":120,"source":"playhead"}"#
    );
    assert_eq!(
        entry(&mut ctx, "{bound: 'out', duration: 120, playhead: 2}"),
        r#"{"start":0,"end":2,"source":"playhead"}"#
    );
}

#[test]
fn metadata_duration_plan_never_wipes_a_trim_range_the_user_is_working_on() {
    let mut ctx = player_core_context();
    fn plan(ctx: &mut Context, args: &str) -> String {
        eval_json(ctx, &format!("PlayerCore.metadataDurationPlan({args})"))
    }
    // Not trimming: the whole clip is the range, as before.
    assert_eq!(plan(&mut ctx, "{trimActive: false, viewDuration: 30, duration: 30.02}"), r#""reset""#);
    // The same duration (or no usable one) reuses the initial build.
    assert_eq!(plan(&mut ctx, "{trimActive: false, viewDuration: 30, duration: 30}"), r#""keep""#);
    assert_eq!(plan(&mut ctx, "{trimActive: true, viewDuration: 30, duration: NaN}"), r#""keep""#);
    // Trim with a framed view whose container duration differs: keep the range, clamp it.
    assert_eq!(plan(&mut ctx, "{trimActive: true, viewDuration: 30, duration: 29.97}"), r#""reclamp""#);
    // Trim entered before any duration was known: frame it now.
    assert_eq!(plan(&mut ctx, "{trimActive: true, viewDuration: 0, duration: 30}"), r#""reframe""#);
    assert_eq!(plan(&mut ctx, "{trimActive: true, viewDuration: null, duration: 30}"), r#""reframe""#);
}

#[test]
fn marker_clusters_group_markers_that_would_overlap_on_the_timeline() {
    let mut ctx = player_core_context();
    fn clusters(ctx: &mut Context, markers: &str, view: &str) -> String {
        eval_json(
            ctx,
            &format!(
                "PlayerCore.clusterTimelineMarkers({markers}, {{view: {view}, widthPx: 600, minGapPx: 18}}).map((c) => [c.t_s, c.count, c.markers.map((m) => m.id), c.top.id, +c.leftPercent.toFixed(2)])"
            ),
        )
    }

    // Two markers at the same instant always share a cluster; the notable one leads.
    assert_eq!(
        clusters(
            &mut ctx,
            "[{id:'k', t_s: 20, kind: 'kill', category:'kill', pluginMarker: true}, {id:'3k', t_s: 20, kind: 'multikill', category:'spree', pluginMarker: true}]",
            "{start: 0, span: 30}"
        ),
        r#"[[20,2,["k","3k"],"3k",66.67]]"#
    );
    // 30 s over 600 px is 20 px/s: markers 0.5 s (10 px) apart merge, 1 s (20 px) apart do not.
    assert_eq!(
        clusters(
            &mut ctx,
            "[{id:'a', t_s: 5, kind:'ChampionKill'}, {id:'b', t_s: 5.5, kind:'ChampionKill'}, {id:'c', t_s: 6.5, kind:'ChampionKill'}]",
            "{start: 0, span: 30}"
        ),
        r#"[[5,2,["a","b"],"a",16.67],[6.5,1,["c"],"c",21.67]]"#
    );
    // Zooming in separates them again.
    assert_eq!(
        clusters(
            &mut ctx,
            "[{id:'a', t_s: 5, kind:'ChampionKill'}, {id:'b', t_s: 5.5, kind:'ChampionKill'}]",
            "{start: 4, span: 3}"
        ),
        r#"[[5,1,["a"],"a",33.33],[5.5,1,["b"],"b",50]]"#
    );
    // Markers outside the visible window are left out entirely.
    assert_eq!(
        clusters(
            &mut ctx,
            "[{id:'a', t_s: 1, kind:'ChampionKill'}, {id:'b', t_s: 25, kind:'ChampionKill'}]",
            "{start: 10, span: 10}"
        ),
        "[]"
    );
    // Input order does not matter, and nothing is dropped.
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.clusterTimelineMarkers([{id:'b', t_s: 9}, {id:'a', t_s: 2}, {id:'c', t_s: 2}], {view: {start:0, span:30}, widthPx: 600, minGapPx: 18}).flatMap((c) => c.markers.map((m) => m.id)).join('')"
        ),
        "acb"
    );
    // Without a measured width only identical instants merge.
    assert_eq!(
        eval(
            &mut ctx,
            "PlayerCore.clusterTimelineMarkers([{id:'a', t_s: 2}, {id:'b', t_s: 2}, {id:'c', t_s: 2.2}], {view: {start:0, span:30}, widthPx: 0}).map((c) => c.count).join(',')"
        ),
        "2,1"
    );
}

#[test]
fn marker_tooltip_text_names_the_event_and_when_it_happened() {
    let mut ctx = player_core_context();
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerTooltipText({t_s: 20, kind: 'multikill', pluginMarker: true, label: '3K Multikill'}, null)"),
        "3K Multikill · 0:20"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerTooltipText({t_s: 74.6, kind: 'kill', pluginMarker: true, label: 'Kill', victim: 'bot_alpha'}, null)"),
        "Kill → bot_alpha · 1:15"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerTooltipText({t_s: 11.2, kind: 'Bookmark'}, null)"),
        "Bookmark · 0:11"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerTooltipText({t_s: 3, kind: 'ChampionKill', actor: 'Ahri', victim: 'Zed'}, null)"),
        "Champion Kill → Zed · 0:03"
    );
    assert_eq!(
        eval(&mut ctx, "PlayerCore.markerClusterTooltipLines([{t_s: 20, kind: 'kill', pluginMarker: true, label: 'Kill'}, {t_s: 20, kind: 'multikill', pluginMarker: true, label: '3K Multikill'}], null, 1).join('|')"),
        "Kill · 0:20|+1 more"
    );
}

#[test]
fn review_header_meta_shows_the_file_name_only_when_the_title_is_not_it() {
    let mut ctx = player_core_context();
    let mut meta = |args: &str| eval(&mut ctx, &format!("PlayerCore.reviewClipMetaText({args})"));
    // The title is the file name: say it once, in the title.
    assert_eq!(
        meta("{title: 'cs2_replay_mirage', fileName: 'cs2_replay_mirage.mp4', sizeLabel: '28.0 MB', durationS: 30}"),
        "0:30 · 28.0 MB"
    );
    assert_eq!(
        meta("{title: 'CS2_Replay_Mirage.MP4', fileName: 'cs2_replay_mirage.mp4', sizeLabel: '28.0 MB', durationS: 30}"),
        "0:30 · 28.0 MB"
    );
    // A real title leaves the file name useful.
    assert_eq!(
        meta("{title: 'Mirage', fileName: 'cs2_replay_mirage.mp4', sizeLabel: '28.0 MB', durationS: 30}"),
        "0:30 · 28.0 MB · cs2_replay_mirage.mp4"
    );
    // Duration is optional until the video reports it.
    assert_eq!(
        meta("{title: 'Mirage', fileName: 'a.mp4', sizeLabel: '1.0 MB'}"),
        "1.0 MB · a.mp4"
    );
    assert_eq!(
        meta("{title: 'a', fileName: 'a.mp4', sizeLabel: '1.0 MB', durationS: 0}"),
        "1.0 MB"
    );
}

#[test]
fn export_success_text_is_plain_language_with_the_new_length() {
    let mut ctx = player_core_context();
    let mut text = |args: &str| eval(&mut ctx, &format!("PlayerCore.exportSuccessText({args})"));
    assert_eq!(text("12.43"), "Clip created · 12.4 s");
    assert_eq!(text("59.96"), "Clip created · 1:00");
    assert_eq!(text("185"), "Clip created · 3:05");
    assert_eq!(text("NaN"), "Clip created");
    assert_eq!(text("12.4, 'Road to ace'"), "Added to “Road to ace” · 12.4 s");
}

#[test]
fn space_and_enter_defer_to_the_focused_control() {
    let mut ctx = player_core_context();
    for (code, target, expected) in [
        ("Space", "{tagName:'BUTTON'}", true),
        ("Enter", "{tagName:'BUTTON'}", true),
        ("Space", "{tagName:'A'}", true),
        ("Space", "{tagName:'SUMMARY'}", true),
        ("Space", "{tagName:'SELECT'}", true),
        ("Space", "{tagName:'INPUT'}", true),
        ("Space", "{tagName:'DIV', role:'menuitem'}", true),
        ("Enter", "{tagName:'DIV', role:'tab'}", true),
        ("Space", "{tagName:'DIV', isContentEditable:true}", true),
        ("Space", "{tagName:'DIV'}", false),
        ("Space", "{tagName:'VIDEO'}", false),
        ("Space", "null", false),
        ("ArrowRight", "{tagName:'BUTTON'}", false),
        ("KeyK", "{tagName:'BUTTON'}", false),
    ] {
        assert_eq!(
            eval(&mut ctx, &format!("PlayerCore.keyDefersToFocusedControl('{code}', {target})")),
            expected.to_string(),
            "{code} on {target}"
        );
    }
}

#[test]
fn encoder_timeout_alert_keeps_recovery_advice_and_links_to_the_encoder() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var window = { setTimeout() {}, clearTimeout() {} };
      var elements = {}, opened;
      var $ = id => elements[id] ??= {};
      function openSettingsTab(tab, opts) { opened = [tab, opts.scrollTo]; }
    "#)).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/feedback.js"))).unwrap();
    eval(&mut ctx, r#"showEncoderTimeout({title: "Video encoder timed out", message: "Restarting automatically."})"#);
    assert_eq!(eval(&mut ctx, r#"$("error").textContent"#), "Video encoder timed out. Restarting automatically.");
    assert_eq!(eval(&mut ctx, r#"$("error-action").onclick(); opened.join(",")"#), "settings-tab-recording,set-encoder");
    assert_eq!(eval(&mut ctx, r#"explainError("request timed out").message.includes("connection")"#), "true");
}

#[test]
fn failed_replay_warning_identifies_the_save_and_offers_storage_settings() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes("function openStorageSettings() {}")).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/feedback.js"))).unwrap();
    let alert = r#"explainError("Replay not saved. Not enough disk space on the library drive.")"#;
    assert_eq!(eval(&mut ctx, &format!("{alert}.message.startsWith('Replay not saved.')")), "true");
    assert_eq!(eval(&mut ctx, &format!("{alert}.action.run === openStorageSettings")), "true");
}

#[test]
fn errors_raised_while_a_modal_dialog_is_open_are_shown_inside_it_and_do_not_expire_behind_the_scrim() {
    let mut ctx = player_core_context();
    ctx.eval(Source::from_bytes(r#"
      var timers = [];
      var window = { setTimeout: (fn) => { timers.push(fn); return timers.length; }, clearTimeout: () => {} };
      var elements = {};
      var $ = (id) => elements[id] ??= { textContent: "", hidden: true, open: false, onclick: null, matches: () => false };
      class El {
        constructor(tag) { this.tagName = tag.toUpperCase(); this.children = []; this.className = ""; this.textContent = ""; this.attrs = {}; this.parent = null; }
        append(...nodes) { for (const n of nodes) { n.parent = this; this.children.push(n); } }
        setAttribute(k, v) { this.attrs[k] = v; }
        addEventListener() {}
        remove() { if (this.parent) this.parent.children = this.parent.children.filter((c) => c !== this); }
      }
      var dialog = new El("dialog");
      var openDialogs = [dialog];
      var closeListener = null;
      var collect = (node, out) => { for (const c of node.children) { if (c.className === "dialog-error") out.push(c); collect(c, out); } return out; };
      var document = {
        createElement: (tag) => new El(tag),
        querySelectorAll: (sel) => sel === "dialog[open]" ? openDialogs : collect(dialog, []),
        addEventListener: (type, fn) => { if (type === "close") closeListener = fn; },
      };
    "#)).unwrap();
    ctx.eval(Source::from_bytes(include_str!("../ui/feedback.js"))).unwrap();
    // A raw error while the dialog is open: message + raw Details inline in the dialog.
    eval(&mut ctx, r#"setError("os error 5: access denied while writing cfg");"#);
    assert_eq!(eval(&mut ctx, "collect(dialog, []).length"), "1");
    assert_eq!(
        eval(&mut ctx, "collect(dialog, [])[0].children.map((c) => c.tagName).join(',')"),
        "DIV,DETAILS"
    );
    assert_eq!(
        eval(&mut ctx, "collect(dialog, [])[0].children[1].children[1].textContent"),
        "os error 5: access denied while writing cfg",
        "the raw detail is kept"
    );
    // The expiry timer fires while the dialog is still open: the error stays.
    eval(&mut ctx, "timers.splice(0).forEach((fn) => fn());");
    assert_eq!(eval(&mut ctx, r#"$("error-toast").hidden"#), "false");
    assert_eq!(eval(&mut ctx, "collect(dialog, []).length"), "1");
    // The dialog closes: the inline copy goes, the toast gets a fresh lifetime, then expires.
    eval(&mut ctx, "openDialogs = []; closeListener({ target: { tagName: 'DIALOG' } });");
    assert_eq!(eval(&mut ctx, "collect(dialog, []).length"), "0");
    assert_eq!(eval(&mut ctx, r#"$("error-toast").hidden"#), "false");
    eval(&mut ctx, "timers.splice(0).forEach((fn) => fn());");
    assert_eq!(eval(&mut ctx, r#"$("error-toast").hidden"#), "true");
}
