//! Structural contract for the review player DOM: Clipline owns the controls,
//! the browser owns nothing, and the UI stays split into testable assets.

use std::fs;
use std::io::BufReader;
use std::path::Path;

fn index_html() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/index.html");
    fs::read_to_string(path).expect("read ui/index.html")
}

#[test]
fn shell_notices_have_live_regions_and_keyboard_controls() {
    let html = index_html();
    for required in [
        "id=\"notice\" role=\"status\"",
        "id=\"error\" role=\"alert\"",
        "id=\"error-dismiss\"",
        "id=\"error-details\"",
    ] {
        assert!(html.contains(required), "missing {required}");
    }
}

#[test]
fn recycle_confirmation_names_its_content_and_defaults_to_cancel() {
    let html = index_html();
    for required in [
        "aria-labelledby=\"confirm-title\"",
        "aria-describedby=\"confirm-detail confirm-recycle-hint confirm-favorite\"",
        "id=\"confirm-cancel\" type=\"button\" autofocus",
        "id=\"confirm-thumb\"",
        "id=\"confirm-favorite\"",
        "id=\"recycle-message\" role=\"status\"",
        "id=\"recycle-undo\"",
    ] {
        assert!(html.contains(required), "missing {required}");
    }
}

const APP_UI_JS: &[&str] = &[
    "desktop-core.js",
    "presentation-core.js",
    "cloud-core.js",
    "gallery-window-core.js",
    "gallery-search-core.js",
    "gallery-card-core.js",
    "gallery-date-core.js",
    "gallery-nav-core.js",
    "window-lifecycle-core.js",
    "support-core.js",
    "app-core.js",
    "feedback.js",
    "settings.js",
    "settings-capture.js",
    "settings-ffmpeg-games.js",
    "settings-game-plugins.js",
    "settings-dev-plugins.js",
    "library.js",
    "library-cards.js",
    "library-gallery.js",
    "library-rails.js",
    "cloud.js",
    "review-audio-output.js",
    "league-spells.js",
    "league-combo.js",
    "review-player.js",
    "review-clips.js",
    "review-timeline.js",
    "support.js",
    "first-run-settings.js",
    "first-run.js",
    "main.js",
];

fn read_ui_js(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui").join(name);
    fs::read_to_string(path).unwrap_or_else(|err| panic!("read ui/{name}: {err}"))
}

/// Frozen v1.0.0 CS2 plugin fixture. The real plugin is installed from GitHub, so
/// `clipline-app` ships no CS2 plugin manifest of its own.
fn frozen_cs2_fixture_manifest() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/clipline-plugin.json",
    );
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read frozen cs2 fixture {path:?}: {err}"))
}

/// The CS2 `Setup` tab is host-owned (`src/game_plugins.rs`), so UI tests render
/// exactly what the host injects for an approved external `cs2_gsi` plugin.
fn host_cs2_setup_tab_json() -> String {
    let game_plugins_rs =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/game_plugins.rs"))
            .expect("read src/game_plugins.rs");
    game_plugins_rs
        .split("const HOST_CS2_GSI_SETUP_TAB_JSON: &str = r#\"")
        .nth(1)
        .and_then(|rest| rest.split("\"#;").next())
        .expect("HOST_CS2_GSI_SETUP_TAB_JSON")
        .to_string()
}

/// Presentation JS that merges an external plugin's manifest presentation with the
/// host-injected CS2 enable prompt, row notice, and `Setup` tab.
const HOST_CS2_INJECTION_JS: &str = r#"
const cs2Presentation = Object.assign({}, cs2Manifest.presentation, {
    on_enable_workflow: "cs2_gsi_prompt_on_enable",
    row_notice_provider: "cs2_gsi_status",
    settings_tabs: (cs2Manifest.presentation.settings_tabs || []).concat([cs2SetupTab]),
});
"#;

#[test]
fn review_releases_hidden_gallery_and_restores_the_first_scroll_position() {
    let review = read_ui_js("review-player.js");
    let open = js_function_body(&review, "openClip");
    let close = js_function_body(&review, "closeReview");
    let save = open
        .find("if (!currentClip) galleryScrollTopBeforeReview = galleryScrollRoot().scrollTop;")
        .expect("capture scroll only when entering Review");
    assert!(save < open.find("currentClip = clip;").unwrap());
    assert!(open.contains("clearHeavyGalleryDom();"));
    assert!(
        close.find("renderClips();").unwrap()
            < close.find("galleryScrollRoot().scrollTop = galleryScrollTopBeforeReview;").unwrap()
    );
    let gallery = read_ui_js("library-gallery.js");
    assert!(js_function_body(&gallery, "renderCloudClips")
        .contains("if ($(\"gallery-view\").hidden) return;"));
}

#[test]
fn group_bridge_stages_its_poster_before_arming_media() {
    let html = index_html();
    assert!(html.contains("id=\"group-preload-video\" muted preload=\"none\""));
    let library = read_ui_js("library.js");
    let stage = js_function_body(&library, "preloadNextGroupMember");
    assert!(stage.contains("preload.dataset.groupClipPath = next.path"));
    assert!(stage.contains("preload.poster = poster"));
    assert!(!stage.contains("preload.src ="));
    let update = js_function_body(&library, "updateGroupPlaybackPreload");
    assert!(update.contains("PlayerCore.shouldPreloadGroupMember("));
    assert!(update.contains("preload.src = convertFileSrc("));
    let main = read_ui_js("main.js");
    assert!(main.contains("updateGroupPlaybackPreload(true);"));
    assert!(main.contains("video.addEventListener(\"loadeddata\", finishGroupPlaybackBridge)"));
}

#[test]
fn settings_parks_review_media_without_closing_the_clip() {
    use boa_engine::{Context, Source};

    let review = read_ui_js("review-player.js");
    let park = js_function_body(&review, "parkReviewPlaybackForSettings");
    let restore = js_function_body(&review, "restoreParkedReviewPlayback");
    let preview = js_function_body(&review, "requestSelectedAudioPreview");
    let mut context = Context::default();
    context
        .eval(Source::from_bytes(&format!(
            r#"
            let parkedReviewPlayback = null;
            let currentClip = {{path: 'clip.mp4', markers: {{audio_tracks: ['game', 'mic']}}}};
            let renamePending = false, renameFilePending = false;
            let exportPlayInFlight = false, groupPickerExport = null;
            const groupCompilationInflight = new Map();
            let trimStart = 2, trimEnd = 12, activeGroupName = 'group';
            let playhead = 9;
            let selectedAudioTrackIds = new Set(['mic']);
            let currentReviewAudioKey = 'mic';
            const video = {{playbackRate: 2}};
            const buttons = new Map([['copy-clip', {{}}], ['export-clip', {{}}]]);
            const $ = id => buttons.get(id);
            const PlayerCore = {{
                sameClipPath: (a, b) => a === b,
                reviewSelectionNeedsPreview: () => true,
            }};
            const work = [];
            const reviewPlayheadTime = () => playhead;
            const releaseReviewVideoSource = () => work.push('release');
            const clearReviewAudioSidecars = mode => work.push(mode);
            const clearGroupPlaybackPreload = () => work.push('preload');
            const setReviewVideoSource = (path, options) => work.push(
                path, options.resumeTime, options.rate,
                options.trimRange ? options.trimRange.start + '-' + options.trimRange.end : 'pending-trim'
            );
            const clipAudioTracks = clip => clip.markers?.audio_tracks ?? [];
            const selectedAudioTrackIdsForClip = clip =>
                clipAudioTracks(clip).filter(id => selectedAudioTrackIds.has(id));
            const audioSelectionKey = () => 'mic';
            const reviewSourceGeneration = 1, reviewAudioOutputState = {{}};
            const dispatchReviewAudioOutput = event => work.push(event.kind);
            const refreshReviewAudioDriftTimer = () => {{}};
            function requestSelectedAudioPreview() {{ {preview} }}
            function parkReviewPlaybackForSettings() {{ {park} }}
            function restoreParkedReviewPlayback() {{ {restore} }}
            for (const button of buttons.values()) {{
                button.disabled = true;
                parkReviewPlaybackForSettings();
                button.disabled = false;
            }}
            for (const setBusy of [
                value => renamePending = value,
                value => renameFilePending = value,
                value => exportPlayInFlight = value,
                value => groupPickerExport = value,
                value => value ? groupCompilationInflight.set('group', {{}}) : groupCompilationInflight.clear()
            ]) {{
                setBusy(true);
                parkReviewPlaybackForSettings();
                setBusy(false);
            }}
            if (parkedReviewPlayback || work.length) throw Error('parked during a clip action');
            parkReviewPlaybackForSettings();
            parkReviewPlaybackForSettings();
            if (parkedReviewPlayback.path !== 'clip.mp4'
                || parkedReviewPlayback.resumeTime !== 9
                || parkedReviewPlayback.trim.start !== 2
                || parkedReviewPlayback.trim.end !== 12
                || !parkedReviewPlayback.audioSelection.has('mic')
                || parkedReviewPlayback.group !== 'group'
                || currentClip.path !== 'clip.mp4') throw Error('lost review state');
            restoreParkedReviewPlayback();
            restoreParkedReviewPlayback();
            if (work.join(',') !== 'release,direct,preload,clip.mp4,9,2,2-12,sidecars') {{
                throw Error('unexpected media work: ' + work.join(','));
            }}
            parkReviewPlaybackForSettings();
            currentClip = {{path: 'different.mp4'}};
            restoreParkedReviewPlayback();
            if (parkedReviewPlayback || work.length !== 11) throw Error('restored an old clip');

            currentClip = {{path: 'cloud.mp4'}};
            selectedAudioTrackIds = new Set();
            trimStart = trimEnd = playhead = 0;
            work.length = 0;
            parkReviewPlaybackForSettings();
            restoreParkedReviewPlayback();
            if (work.includes('muted')) throw Error('restore muted a trackless clip');
            if (work.join(',') !== 'release,direct,preload,cloud.mp4,0,2,pending-trim') {{
                throw Error('unexpected restore before loadedmetadata: ' + work.join(','));
            }}
            "#
        )))
        .unwrap_or_else(|err| panic!("park and restore must preserve review state and audio: {err}"));

    let timeline = read_ui_js("review-timeline.js");
    let toggle = js_function_body(&timeline, "toggleSettings");
    assert!(toggle.contains("parkReviewPlaybackForSettings();"));
    assert!(toggle.contains("restoreParkedReviewPlayback();"));
    assert!(!toggle.contains("suspendReviewPlayback("));
    let open = js_function_body(&review, "openClip");
    assert!(
        open.find("parkedReviewPlayback = null;").unwrap()
            < open.find("toggleSettings(false);").unwrap()
    );
    let main = read_ui_js("main.js");
    assert!(js_function_body(&main, "releaseBackgroundUi").contains("parkedReviewPlayback = null;"));
}

#[test]
fn gallery_posters_evict_beyond_the_scroll_root_and_rails_release_images() {
    let cards = read_ui_js("library-cards.js");
    let observer = js_function_body(&cards, "createGalleryPosterObserver");
    assert!(observer.contains("const root = galleryScrollRoot();"));
    assert!(observer.contains("root, rootMargin: \"400px 0px\""));
    assert!(observer.contains("root, rootMargin: \"1200px 0px\""));
    assert!(observer.contains("img.src = \"\";"));
    assert!(observer.contains("queuePosterWork("));
    assert!(!observer.contains("posterCacheDelete("));
    assert!(!observer.contains(".unobserve("));
    let library = read_ui_js("library.js");
    for name in ["gameEventPortrait", "gameEventIcon"] {
        let body = js_function_body(&library, name);
        assert!(body.contains("img.loading = \"lazy\";"));
        assert!(body.contains("img.decoding = \"async\";"));
    }
    let rails = read_ui_js("library-rails.js");
    {
        let body = js_function_body(&rails, "renderReviewSideRail");
        let blank = body.find("img.src = \"\";").unwrap();
        assert!(
            blank < body.find("if (railModel.mode === \"group\")").unwrap(),
            "renderReviewSideRail must release images on clip switches"
        );
        assert!(blank < body.find("list.replaceChildren();").unwrap());
    }
}

#[test]
fn inactive_window_pauses_rail_animation_and_keeps_memory_polling() {
    let css = styles_css();
    let pause = "body.window-unfocused .rail-game.active::before";
    assert!(css.find(pause).unwrap() > css.find(".rail-game.active::before").unwrap());
    assert_eq!(
        css_decl_value(css_rule_body(&css, pause), "animation-play-state"),
        Some("paused")
    );
    let base_end = css.find(".card:hover .card-play svg").unwrap();
    assert_eq!(css_decl_value(css_rule_body(&css[..base_end], ".card-play svg"), "filter"), None);
    assert!(css_rule_body(&css, ".card:hover .card-play svg").contains("drop-shadow("));
    let main = read_ui_js("main.js");
    assert!(main.contains("window.addEventListener(\"blur\", syncWindowFocus)"));
    assert!(main.contains("window.addEventListener(\"focus\", syncWindowFocus)"));
    assert!(main.contains("  syncWindowFocus();\n  syncMemoryPolling();\n});"));
    let poll = js_function_body(&main, "syncMemoryPolling");
    assert!(poll.contains("}, 5000);") && !poll.contains("hasFocus"));
}

#[test]
fn settings_defers_game_lists_but_seeds_plugin_defaults() {
    let html = index_html();
    let description = html.split("id=\"support-description\"").nth(1).unwrap();
    assert!(description.split('>').next().unwrap().contains("spellcheck=\"false\""));
    let settings = settings_js();
    let fill = js_function_body(&settings, "fillSettings");
    assert!(fill.contains("ensureGamePluginDefaults();"));
    assert!(fill.contains("if (settingsOpen) renderSettingsGameLists();"));
    let render = js_function_body(&settings, "renderSettingsGameLists");
    for call in ["renderGamePlugins();", "renderCustomGames();", "renderIgnoredSteamGames();"] {
        assert!(render.contains(call));
        assert!(!fill.contains(call));
    }
    let review = review_js();
    assert!(js_function_body(&review, "toggleSettings").contains("renderSettingsGameLists();"));
    let sync = js_function_body(&settings, "syncGamePluginCatalog");
    assert!(sync.contains("if (changed && clipsCache.length) renderClips();"));
}

#[test]
fn hidden_game_settings_read_live_values_and_skip_identical_catalog_refreshes() {
    use boa_engine::{Context, Source};

    let mut context = Context::default();
    context
        .eval(Source::from_bytes(
            r#"
            var settingsOpen = false, currentClip = null, clipsCache = [{}];
            var currentSettings = {hotkey: 'F6', games: {plugins: {}}};
            var settingsDraft = {hotkey: 'F7', games: {plugins: {}}};
            var gamePlugins = [], gamePluginSettings = {}, gamePluginSettingsDialogPluginId = null;
            var renders = 0, detectionUpdates = 0;
            var $ = () => { throw Error('rendered hidden game list'); };
            var document = {querySelector() { return {checked: true}; }};
            var PlayerCore = {normalizeGameReviewSettings(value) { return value || {}; }};
            var renderClips = () => ++renders;
            var updateGameDetectionStatus = () => ++detectionUpdates;
            "#,
        ))
        .unwrap();
    for name in ["settings.js", "settings-game-plugins.js"] {
        context.eval(Source::from_bytes(&read_ui_js(name))).unwrap();
    }
    context
        .eval(Source::from_bytes(
            r#"
            const plugin = {id: 'example', name: 'Example'};
            settingsIndicatorBaseline = currentSettings;
            if (!settingsHaveUnsavedChanges()) throw Error('missing existing edit');
            syncGamePluginCatalog([plugin]);
            syncGamePluginCatalog([{name: 'Example', id: 'example'}]);
            if (renders !== 1 || detectionUpdates !== 2 || !gamePluginSettings.example)
                throw Error('identical catalogs should refresh status only');
            if (!settingsHaveUnsavedChanges()) throw Error('lost existing edit');
            settingsDraft.hotkey = currentSettings.hotkey;
            settingsDraft.games.plugins = readGamePluginSettings();
            if (settingsHaveUnsavedChanges()) throw Error('plugin defaults made the draft dirty');
            gamePluginSettings.example.enabled = false;
            if (readGamePluginSettings().example.enabled)
                throw Error('stale hidden checkbox overrode the current setting');
            syncGamePluginCatalog([plugin]);
            if (renders !== 2) throw Error('missed an effective settings change');
            syncGamePluginCatalog([{...plugin, name: 'Renamed'}]);
            if (renders !== 3) throw Error('missed a catalog change');
            "#,
        ))
        .unwrap_or_else(|err| panic!("plugin defaults and catalog refresh must work without Settings DOM: {err}"));
}

#[test]
fn experimental_hybrid_capture_is_withdrawn() {
    let html = index_html();
    let settings_capture = read_ui_js("settings-capture.js");
    assert!(
        !html.contains("experimental_hybrid")
            && !html.contains("Experimental game capture")
            && !settings_capture.contains("experimental_hybrid")
            && !settings_capture.contains("experimental_print_window")
            && !settings_capture.contains("experimental_waiting_black"),
        "the withdrawn hybrid backend must not remain in settings or status copy"
    );
}

#[test]
fn capture_backend_settings_expose_auto_wgc_and_fullscreen_fallback() {
    let html = index_html();
    let summary = read_ui_js("settings-capture.js");
    assert!(html.contains("<option value=\"auto\">Automatic (recommended)</option>"));
    assert!(html.contains("<option value=\"wgc\">Windows Graphics Capture</option>"));
    assert!(html.contains("<option value=\"fallback\">Fallback mode</option>"));
    assert!(!html.contains("<option value=\"default\">"));
    assert!(!html.contains("<option value=\"desktop_duplication\">"));
    assert!(summary.contains("fullscreen"));
    assert!(summary.contains("Windows 10"));
    // Automatic (on Windows 10) and Fallback both duplicate the whole display;
    // the cover guard is best-effort, so neither may promise game-only capture.
    assert_eq!(
        summary
            .matches("entire display, including notifications, overlays, and the taskbar")
            .count(),
        2
    );
    assert!(!summary.contains("no other app covers it"));
}

#[test]
fn legacy_buffer_setting_mirrors_the_replay_window() {
    let html = index_html();
    let settings = settings_js();

    assert!(
        html.contains("<input id=\"set-buffer\" type=\"hidden\" value=\"60\" />"),
        "the hidden compatibility value must match the default replay window"
    );
    assert!(
        settings
            .matches("$(\"set-buffer\").value = replay;")
            .count()
            >= 2
            && settings.contains("buffer_seconds: replay,"),
        "loading, editing, and saving settings must mirror replay_window_s into buffer_seconds"
    );
    assert!(
        !settings.contains("replay + 15")
            && !settings.contains("BUFFER_HEADROOM_S")
            && !settings.contains("replay_window_s) || 60) + 15"),
        "the removed fixed retention headroom must not survive in the UI"
    );
}

#[test]
fn purple_theme_is_selectable_and_covers_the_theme_palette() {
    let html = index_html();
    let settings = settings_js();
    let css = styles_css();
    let classic = css_rule_body(&css, ":root[data-theme=\"classic\"]");
    let purple = css_rule_body(&css, ":root[data-theme=\"purple\"]");

    assert!(
        html.contains("<option value=\"purple\">Purple")
            && settings.contains("if (theme === \"booth\")")
            && settings.contains("document.documentElement.dataset.theme = theme;"),
        "Purple must use the existing instant-preview theme selector"
    );
    assert_theme_palette(&css, "purple");
    assert_ne!(
        css_decl_value(purple, "--accent-rgb"),
        css_decl_value(classic, "--accent-rgb"),
        "Purple needs its own accent palette"
    );
}

#[test]
fn pink_theme_is_selectable_and_covers_the_theme_palette() {
    let html = index_html();
    let css = styles_css();
    let pink = css_rule_body(&css, ":root[data-theme=\"pink\"]");

    assert!(html.contains("<option value=\"pink\">Pink (deep rose)</option>"));
    assert_theme_palette(&css, "pink");
    assert_ne!(
        css_decl_value(pink, "--accent"),
        css_decl_value(pink, "--rec"),
        "Pink controls must stay distinct from recording state"
    );
}

#[test]
fn oled_theme_is_true_black_and_covers_the_theme_palette() {
    let html = index_html();
    let css = styles_css();
    let oled = css_rule_body(&css, ":root[data-theme=\"oled\"]");

    assert!(html.contains("<option value=\"oled\">OLED (true black)</option>"));
    assert_theme_palette(&css, "oled");
    assert_eq!(css_decl_value(oled, "--bg"), Some("#000000"));
}

#[test]
fn neutral_dark_and_light_themes_are_complete_and_selectable() {
    let html = index_html();
    let css = styles_css();
    let dark = css_rule_body(&css, ":root[data-theme=\"dark\"]");
    let light = css_rule_body(&css, ":root[data-theme=\"light\"]");

    assert!(html.contains("<option value=\"dark\">Dark (neutral)</option>"));
    assert!(html.contains("<option value=\"light\">Light (neutral)</option>"));
    assert_theme_palette(&css, "dark");
    assert_theme_palette(&css, "light");
    assert_eq!(css_decl_value(dark, "--bg"), Some("#111315"));
    assert_eq!(css_decl_value(light, "color-scheme"), Some("light"));
    assert_eq!(css_decl_value(light, "--bg"), Some("#f4f6f8"));
}

#[test]
fn themed_controls_do_not_assume_dark_surfaces() {
    let css = styles_css();
    let danger = css_rule_body(&css, "button.danger");
    let danger_hover = css_rule_body(&css, "button.danger:hover");
    let menu_danger = css_rule_body(&css, ".context-menu button.danger-text");
    let first_run_step = css_rule_body(
        &css,
        ".first-run-steps li.active span,\n.first-run-steps li.complete span",
    );
    let trim = css_rule_body(&css, "#trim-mode-toggle");
    let trim_active = css_rule_body(&css, "#trim-mode-toggle.active");
    let capture_glow = css_rule_body(&css, ".rail-game.active > img");
    let stopped_overlay = css_rule_body(&css, ".rail-game.stopped::after");

    assert_eq!(css_decl_value(danger, "color"), Some("var(--rec)"));
    assert!(
        css_decl_value(danger, "border-color").is_some_and(|value| value.contains("var(--rec)"))
    );
    assert!(css_decl_value(danger_hover, "background")
        .is_some_and(|value| value.contains("var(--rec)")));
    assert_eq!(css_decl_value(menu_danger, "color"), Some("var(--rec)"));
    assert_eq!(
        css_decl_value(first_run_step, "color"),
        Some("var(--accent-text)")
    );
    assert_eq!(css_decl_value(trim, "color"), Some("var(--text)"));
    assert_eq!(
        css_decl_value(trim, "border"),
        Some("1px solid var(--line-strong)")
    );
    assert_eq!(css_decl_value(trim, "background"), Some("var(--panel-2)"));
    assert_eq!(
        css_decl_value(trim_active, "color"),
        Some("var(--accent-text)")
    );
    assert_eq!(
        css_decl_value(trim_active, "border-color"),
        Some("var(--accent)")
    );
    assert_eq!(
        css_decl_value(trim_active, "background"),
        Some("var(--accent)")
    );
    assert!(css_decl_value(capture_glow, "filter")
        .is_some_and(|value| value.contains("rgba(var(--accent-rgb)")));
    assert!(css_decl_value(stopped_overlay, "background")
        .is_some_and(|value| value.contains("rgba(var(--scrim-a-rgb)")));
    for dark_only_color in ["#ffc9c9", "#ffdfe1", "#ff7b86", "#fecdd3"] {
        assert!(
            !css.contains(dark_only_color),
            "{dark_only_color} must be replaced by a palette token"
        );
    }
}

#[test]
fn clipline_logo_follows_the_selected_theme() {
    let css = styles_css();
    let booth = css_rule_body(&css, ":root");
    let classic = css_rule_body(&css, ":root[data-theme=\"classic\"]");
    let purple = css_rule_body(&css, ":root[data-theme=\"purple\"]");
    let logos = css_rule_body(&css, "img[src=\"assets/clipline-icon.svg\"]");

    assert_eq!(css_decl_value(booth, "--logo-filter"), Some("none"));
    assert_ne!(css_decl_value(classic, "--logo-filter"), Some("none"));
    assert_ne!(css_decl_value(purple, "--logo-filter"), Some("none"));
    assert_eq!(
        css_decl_value(logos, "filter"),
        Some("var(--logo-filter)"),
        "every in-app Clipline logo must use the selected theme's tint"
    );
}

/// Concatenated app UI scripts (everything except player-core.js).
fn main_js() -> String {
    APP_UI_JS
        .iter()
        .map(|name| read_ui_js(name))
        .collect::<Vec<_>>()
        .join("\n")
}

fn player_core_js() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/player-core.js");
    fs::read_to_string(path).expect("read ui/player-core.js")
}

fn styles_css() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/styles.css");
    fs::read_to_string(path).expect("read ui/styles.css")
}

fn css_rule_body<'a>(source: &'a str, selector: &str) -> &'a str {
    let selector_start = source
        .find(selector)
        .unwrap_or_else(|| panic!("missing CSS selector {selector}"));
    let body_start = source[selector_start..]
        .find('{')
        .map(|offset| selector_start + offset + 1)
        .unwrap_or_else(|| panic!("missing CSS block for {selector}"));
    let mut depth = 1usize;
    for (offset, ch) in source[body_start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[body_start..body_start + offset];
                }
            }
            _ => {}
        }
    }
    panic!("unterminated CSS block for {selector}");
}

fn css_decl_value<'a>(rule_body: &'a str, property: &str) -> Option<&'a str> {
    css_declarations(rule_body)
        .find_map(|(name, value)| (name.trim() == property).then(|| value.trim()))
}

fn css_custom_properties(rule_body: &str) -> std::collections::BTreeSet<String> {
    css_declarations(rule_body)
        .map(|(name, _)| name.trim())
        .filter(|name| name.starts_with("--"))
        .map(str::to_owned)
        .collect()
}

fn css_declarations(rule_body: &str) -> impl Iterator<Item = (&str, &str)> {
    rule_body
        .split(';')
        .filter_map(|declaration| declaration.trim().split_once(':'))
}

fn assert_theme_palette(css: &str, theme: &str) {
    // Classic is the reference alternate palette; add new themed tokens there first so this
    // contract requires every other alternate palette to define them too.
    let classic = css_rule_body(css, ":root[data-theme=\"classic\"]");
    let selector = format!(":root[data-theme=\"{theme}\"]");
    let palette = css_rule_body(css, &selector);

    assert_eq!(
        css_custom_properties(palette),
        css_custom_properties(classic)
    );
    assert_eq!(css_decl_value(palette, "--session"), Some("var(--marker)"));
    assert_ne!(
        css_decl_value(palette, "--accent"),
        css_decl_value(palette, "--ok")
    );
    assert_ne!(
        css_decl_value(palette, "--accent"),
        css_decl_value(palette, "--marker")
    );
    assert_ne!(css_decl_value(palette, "--logo-filter"), Some("none"));
}

fn marker_png_alpha_bounds(asset_dir: &str, name: &str) -> ((u32, u32), (u32, u32)) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(asset_dir)
        .join(name);
    let file = fs::File::open(&path).unwrap_or_else(|err| panic!("open {path:?}: {err}"));
    let decoder = png::Decoder::new(BufReader::new(file));
    let mut reader = decoder
        .read_info()
        .unwrap_or_else(|err| panic!("decode {path:?}: {err}"));
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader
        .next_frame(&mut bytes)
        .unwrap_or_else(|err| panic!("read {path:?}: {err}"));
    assert_eq!(
        (info.color_type, info.bit_depth),
        (png::ColorType::Rgba, png::BitDepth::Eight),
        "{name} must stay an 8-bit RGBA PNG so CSS masks use its alpha channel"
    );

    let row_stride = info.width as usize * 4;
    let frame = &bytes[..info.buffer_size()];
    let mut min_x = info.width;
    let mut min_y = info.height;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;
    for y in 0..info.height {
        for x in 0..info.width {
            let alpha = frame[y as usize * row_stride + x as usize * 4 + 3];
            if alpha > 0 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(found, "{name} must include non-transparent marker art");
    (
        (info.width, info.height),
        (max_x - min_x + 1, max_y - min_y + 1),
    )
}

fn png_dimensions(asset_dir: &str, name: &str) -> (u32, u32) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(asset_dir)
        .join(name);
    let file = fs::File::open(&path).unwrap_or_else(|err| panic!("open {path:?}: {err}"));
    let decoder = png::Decoder::new(BufReader::new(file));
    let reader = decoder
        .read_info()
        .unwrap_or_else(|err| panic!("decode {path:?}: {err}"));
    (reader.info().width, reader.info().height)
}

fn js_function_body<'a>(source: &'a str, name: &str) -> &'a str {
    let signature = format!("function {name}(");
    let function_start = source
        .find(&signature)
        .unwrap_or_else(|| panic!("missing JavaScript function {name}"));
    let parameters_start = function_start + signature.len();
    let mut parameter_depth = 1usize;
    let parameters_end = source[parameters_start..]
        .char_indices()
        .find_map(|(offset, ch)| match ch {
            '(' => {
                parameter_depth += 1;
                None
            }
            ')' => {
                parameter_depth -= 1;
                (parameter_depth == 0).then_some(parameters_start + offset + 1)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("unterminated JavaScript parameters for {name}"));
    let body_start = source[parameters_end..]
        .find('{')
        .map(|offset| parameters_end + offset + 1)
        .unwrap_or_else(|| panic!("missing JavaScript function body for {name}"));
    let mut depth = 1usize;
    for (offset, ch) in source[body_start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[body_start..body_start + offset];
                }
            }
            _ => {}
        }
    }
    panic!("unterminated JavaScript function body for {name}");
}

fn settings_js() -> String {
    ["settings.js", "settings-capture.js", "settings-ffmpeg-games.js", "settings-game-plugins.js"]
        .iter()
        .map(|name| read_ui_js(name))
        .collect::<Vec<_>>()
        .join("\n")
}

fn library_js() -> String {
    ["library.js", "library-cards.js", "library-gallery.js", "library-rails.js"]
        .iter()
        .map(|name| read_ui_js(name))
        .collect::<Vec<_>>()
        .join("\n")
}

fn review_js() -> String {
    ["review-player.js", "review-clips.js", "review-timeline.js"]
        .iter()
        .map(|name| read_ui_js(name))
        .collect::<Vec<_>>()
        .join("\n")
}

fn read_src_tree(roots: &[&str]) -> String {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = String::new();
    for root in roots {
        let path = base.join(root);
        if path.is_file() {
            out.push_str(&fs::read_to_string(&path).unwrap_or_else(|err| panic!("read src/{root}: {err}")));
            out.push('\n');
            continue;
        }
        let mut entries: Vec<_> = fs::read_dir(&path)
            .unwrap_or_else(|err| panic!("read src/{root}: {err}"))
            .map(|entry| entry.expect("dir entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .collect();
        entries.sort();
        for path in entries {
            out.push_str(&fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display())));
            out.push('\n');
        }
    }
    out
}

fn app_rs() -> String {
    read_src_tree(&["app.rs", "app"])
}

fn service_rs() -> String {
    read_src_tree(&["service.rs", "service"])
}

fn main_rs() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs");
    fs::read_to_string(path).expect("read src/main.rs")
}

fn tauri_config() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
    fs::read_to_string(path).expect("read tauri.conf.json")
}

fn nsis_hooks() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("windows/hooks.nsh");
    fs::read_to_string(path).expect("read windows/hooks.nsh")
}

fn tauri_standalone_config() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.standalone.conf.json");
    fs::read_to_string(path).expect("read tauri.standalone.conf.json")
}

fn cargo_toml() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    fs::read_to_string(path).expect("read Cargo.toml")
}

#[test]
fn default_capability_only_targets_main_window() {
    let capability =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities/default.json"))
            .expect("read default capability");

    assert!(
        capability.contains("\"windows\": [\"main\"]"),
        "frontend commands should only target Clipline's main window"
    );
    assert!(
        !capability.contains("main-recovery"),
        "recovery windows are intentionally not created or granted frontend command permissions"
    );
}

#[test]
fn renderer_capabilities_match_observed_window_operations() {
    let capability: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities/default.json"),
        )
        .expect("read default capability"),
    )
    .expect("valid default capability JSON");
    let permissions: Vec<_> = capability["permissions"]
        .as_array()
        .expect("capability permissions")
        .iter()
        .map(|permission| permission.as_str().expect("string permission"))
        .collect();

    assert_eq!(
        permissions,
        [
            "core:default",
            "core:window:allow-toggle-maximize",
            "core:window:allow-close",
            "core:window:allow-start-dragging",
            "autostart:allow-enable",
            "autostart:allow-disable",
            "autostart:allow-is-enabled",
        ]
    );
}

#[test]
fn cloud_pages_and_marker_art_cross_narrow_renderer_boundaries() {
    let cloud = read_ui_js("cloud.js");
    let review = review_js();
    let library = library_js();

    assert!(
        cloud.contains("await invoke(\"open_cloud_clip\", { remoteClipId: entry.remote_clip_id })")
    );
    assert!(!cloud.contains("invoke(\"open_cloud_clip_url\""));
    assert!(review.contains("PlayerCore.safeMarkerImage"));
    assert!(review.contains("PlayerCore.markerKindConfig"));
    assert!(library.matches("PlayerCore.markerKindConfig").count() >= 2);
}

#[test]
fn native_shell_prevents_duplicate_clipline_instances() {
    let manifest = cargo_toml();
    let app = app_rs();
    let single_instance_plugin = "tauri_plugin_single_instance::init";
    let single_instance = app
        .find(single_instance_plugin)
        .expect("native shell should register the Tauri single-instance plugin");
    let autostart = app
        .find("tauri_plugin_autostart::init")
        .expect("native shell should register autostart");

    assert!(
        manifest.contains("tauri-plugin-single-instance"),
        "Cargo.toml should depend on the single-instance plugin"
    );
    assert!(
        single_instance < autostart,
        "single-instance plugin must be registered before autostart or other shell plugins"
    );
}

#[test]
fn windows_installer_repairs_webview2_with_bootstrapper() {
    let config = tauri_config();

    assert!(
        config.contains("\"minimumWebview2Version\": \"120.0.2210.55\""),
        "Windows 10 installs must repair/update stale WebView2 runtimes before Clipline starts"
    );
    assert!(
        config.contains("\"webviewInstallMode\"")
            && config.contains("\"type\": \"embedBootstrapper\""),
        "the default NSIS installer should embed the small Evergreen bootstrapper instead of bundling the offline WebView2 installer"
    );
}

#[test]
fn windows_uninstaller_runs_cleanup_helper_only_for_interactive_removal() {
    let config: serde_json::Value =
        serde_json::from_str(&tauri_config()).expect("tauri.conf.json should parse");
    assert_eq!(
        config
            .pointer("/bundle/windows/nsis/installerHooks")
            .and_then(serde_json::Value::as_str),
        Some("windows/hooks.nsh")
    );

    let hooks = nsis_hooks();
    for required in [
        "NSIS_HOOK_PREUNINSTALL",
        "${Silent}",
        "$PassiveMode",
        "$UpdateMode",
        "--uninstall-cleanup --keep-data",
        "nsExec::ExecToLog",
        "--uninstall-cleanup",
        "--delete-recordings",
        "NSIS_HOOK_POSTUNINSTALL",
        "$INSTDIR\\EBWebView",
    ] {
        assert!(
            hooks.contains(required),
            "missing NSIS cleanup contract: {required}"
        );
    }
    assert!(
        !hooks.contains("$LOCALAPPDATA\\Microsoft\\EdgeWebView")
            && !hooks.contains("RMDir /r \"$INSTDIR\""),
        "the uninstaller must not remove shared WebView2 or recursively wipe the install/cache root"
    );
    for folder in ["ffmpeg", "ffmpeg-staging", "cloud-cache", "support-staging", "EBWebView"] {
        assert!(!hooks.contains(&format!("RMDir /r \"$INSTDIR\\{folder}\"")));
    }

    let main = main_rs();
    let cleanup = main
        .find("uninstall::run_if_requested()")
        .expect("main routes uninstall cleanup");
    let elevation = main
        .find("windows::wait_for_elevation_parent_from_args()")
        .expect("main waits for elevation handoff");
    let app = main.find("ipc::run();").expect("main starts the selected shell");
    assert!(
        cleanup < elevation && elevation < app,
        "uninstall cleanup must exit before elevation, diagnostics, single-instance, or shell startup"
    );
}

fn nsis_macro_body<'a>(hooks: &'a str, name: &str) -> &'a str {
    let start = hooks
        .find(&format!("!macro {name}\n"))
        .unwrap_or_else(|| panic!("hooks define {name}"));
    let body = &hooks[start..];
    &body[..body.find("!macroend").expect("macro ends")]
}

#[test]
fn standalone_installer_grants_appcontainer_access_to_its_webview2_runtime() {
    let standalone: serde_json::Value = serde_json::from_str(&tauri_standalone_config())
        .expect("tauri.standalone.conf.json should parse");
    assert_eq!(
        standalone
            .pointer("/bundle/windows/nsis/installerHooks")
            .and_then(serde_json::Value::as_str),
        Some("windows/hooks-standalone.nsh"),
        "only the standalone installer may compile the Fixed Version runtime hooks"
    );
    let standalone_hooks = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("windows/hooks-standalone.nsh"),
    )
    .expect("read windows/hooks-standalone.nsh");
    assert!(standalone_hooks.contains("!define CLIPLINE_STANDALONE_WEBVIEW2\n"));
    assert!(standalone_hooks.contains("!include \"${__FILEDIR__}\\hooks.nsh\""));

    let hooks = nsis_hooks();
    assert!(hooks.contains("!define CLIPLINE_WEBVIEW2_DIR \"$INSTDIR\\wv2\""));

    let grant = nsis_macro_body(&hooks, "CLIPLINE_GRANT_WEBVIEW2_APPCONTAINER_ACCESS dir");
    for required in [
        // Only a deployed Fixed Version runtime is touched.
        "${If} ${FileExists} \"${dir}\\msedgewebview2.exe\"",
        // Absolute tool path and locale-independent SIDs, exactly as documented.
        "nsExec::ExecToLog '\"$SYSDIR\\icacls.exe\" \"${dir}\" /grant *S-1-15-2-2:(OI)(CI)(RX) *S-1-15-2-1:(OI)(CI)(RX)'",
        "Pop $0",
        "${If} $0 == \"0\"",
        // Volumes without ACLs have nothing to grant.
        "FILE_PERSISTENT_ACLS",
        // Windows 11 is unaffected; a Windows 10 failure must not pass silently.
        "${If} ${AtLeastWin11}",
        "MB_RETRYCANCEL",
        "/SD IDCANCEL IDRETRY",
        "Abort \"",
    ] {
        assert!(
            grant.contains(required),
            "missing WebView2 grant contract: {required}"
        );
    }
    // The updater runs the installer passively (/P /UPDATE), where /SD does not
    // answer the dialog: those runs must fail instead of waiting on it.
    let unattended = grant
        .find("${If} $PassiveMode = 1\n")
        .expect("grant checks passive mode");
    assert!(grant[unattended..].contains("${OrIf} $UpdateMode = 1\n"));
    let dialog = grant.find("MessageBox").expect("interactive retry dialog");
    assert!(
        unattended < dialog,
        "unattended installs must abort before the retry dialog"
    );
    let icacls_lines: Vec<_> = hooks.lines().filter(|line| line.contains("icacls.exe")).collect();
    assert_eq!(icacls_lines.len(), 1, "one grant, on the runtime folder only");
    assert!(!icacls_lines[0].contains("/T") && !icacls_lines[0].contains("/reset"));

    let postinstall = nsis_macro_body(&hooks, "NSIS_HOOK_POSTINSTALL");
    let standalone_only = postinstall
        .find("!ifdef CLIPLINE_STANDALONE_WEBVIEW2")
        .expect("grant is compiled into the standalone installer only");
    let insert = postinstall
        .find("!insertmacro CLIPLINE_GRANT_WEBVIEW2_APPCONTAINER_ACCESS \"${CLIPLINE_WEBVIEW2_DIR}\"")
        .expect("postinstall grants the deployed runtime folder");
    let regular = postinstall.find("!else").expect("regular variant branch");
    assert!(standalone_only < insert && insert < regular);
}

#[test]
fn installer_hooks_leave_no_stale_or_orphaned_webview2_runtime() {
    let hooks = nsis_hooks();
    assert!(hooks.contains("!define CLIPLINE_LEGACY_WEBVIEW2_DIR \"$INSTDIR\\webview2-fixed\""));

    // NSIS's `RMDir /r` follows junctions inside the tree, so removal walks
    // the tree itself and only unlinks reparse points.
    let tree = nsis_macro_body(&hooks, "CLIPLINE_DEFINE_REMOVE_TREE un");
    for required in [
        "FindFirst $1 $2 \"$0\\*.*\"",
        "& 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT",
        "RMDir \"$0\\$2\"",
        "Call ${un}CliplineRemoveTree",
    ] {
        assert!(tree.contains(required), "missing tree removal contract: {required}");
    }
    let remove = nsis_macro_body(&hooks, "CLIPLINE_REMOVE_OWN_FOLDER un path");
    assert!(remove.contains("& 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT"));
    assert!(remove.contains("Call ${un}CliplineRemoveTree"));
    for line in hooks.lines().map(str::trim) {
        if line.starts_with("RMDir") || line.starts_with("Delete") {
            assert!(!line.contains('*'), "no wildcard removal: {line}");
            assert!(
                !line.starts_with("RMDir /r"),
                "recursive removal must not follow links: {line}"
            );
        }
        if line.starts_with("!insertmacro CLIPLINE_REMOVE_OWN_FOLDER") {
            assert!(
                line.ends_with(" \"${CLIPLINE_WEBVIEW2_DIR}\"")
                    || line.ends_with(" \"${CLIPLINE_LEGACY_WEBVIEW2_DIR}\""),
                "only Clipline's own runtime folders are removed: {line}"
            );
        }
    }

    // Updates only overwrite files, so the unversioned runtime folder is
    // emptied first, after Clipline (which holds the runtime) has closed.
    let preinstall = nsis_macro_body(&hooks, "NSIS_HOOK_PREINSTALL");
    let standalone_only = preinstall
        .find("!ifdef CLIPLINE_STANDALONE_WEBVIEW2")
        .expect("preinstall clearing is standalone-only");
    let close = preinstall
        .find("!insertmacro CheckIfAppIsRunning \"${MAINBINARYNAME}.exe\" \"${PRODUCTNAME}\"")
        .expect("preinstall closes Clipline first");
    let clear = preinstall
        .find("!insertmacro CLIPLINE_REMOVE_OWN_FOLDER \"\" \"${CLIPLINE_WEBVIEW2_DIR}\"")
        .expect("preinstall clears the runtime folder");
    assert!(standalone_only < close && close < clear);

    // The pre-`wv2` layout is never used again; the regular variant also
    // drops a runtime left by a standalone install it replaced.
    let postinstall = nsis_macro_body(&hooks, "NSIS_HOOK_POSTINSTALL");
    let regular = postinstall.find("!else").expect("regular variant branch");
    let orphan = postinstall
        .find("!insertmacro CLIPLINE_REMOVE_OWN_FOLDER \"\" \"${CLIPLINE_WEBVIEW2_DIR}\"")
        .expect("regular variant removes an orphaned runtime");
    let endif = postinstall.find("!endif").expect("variant block ends");
    let legacy = postinstall
        .find("!insertmacro CLIPLINE_REMOVE_OWN_FOLDER \"\" \"${CLIPLINE_LEGACY_WEBVIEW2_DIR}\"")
        .expect("both variants remove the legacy runtime");
    assert!(regular < orphan && orphan < endif && endif < legacy);

    let postuninstall = nsis_macro_body(&hooks, "NSIS_HOOK_POSTUNINSTALL");
    for required in [
        "!insertmacro CLIPLINE_REMOVE_OWN_FOLDER \"un.\" \"${CLIPLINE_WEBVIEW2_DIR}\"",
        "!insertmacro CLIPLINE_REMOVE_OWN_FOLDER \"un.\" \"${CLIPLINE_LEGACY_WEBVIEW2_DIR}\"",
        "RMDir \"$INSTDIR\"",
    ] {
        assert!(
            postuninstall.contains(required),
            "missing uninstall contract: {required}"
        );
    }
}

#[test]
fn configured_main_window_is_not_created_at_startup() {
    let config: serde_json::Value =
        serde_json::from_str(&tauri_config()).expect("tauri.conf.json should parse");
    let create = config
        .pointer("/app/windows/0/create")
        .and_then(|value| value.as_bool());
    assert_eq!(
        create,
        Some(false),
        "main window config must remain a builder template; cold --autostart creates no WebView"
    );
    let app = app_rs();
    assert!(
        app.contains("autostart launch leaving Destroyed shell without webview"),
        "autostart setup must not build or hide a startup webview"
    );
}

#[test]
fn regular_installer_omits_ffmpeg_resources_for_on_demand_runtime() {
    let config: serde_json::Value =
        serde_json::from_str(&tauri_config()).expect("tauri.conf.json should parse");
    let resources = config
        .pointer("/bundle/resources")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        resources
            .iter()
            .all(|resource| resource.as_str() != Some("ffmpeg/")),
        "regular installer must not embed ffmpeg/; managed runtime is on-demand"
    );
    assert!(
        config.pointer("/build/beforeBundleCommand").is_none(),
        "regular SKU must not run verify-ffmpeg-resource beforeBundleCommand"
    );

    let standalone: serde_json::Value = serde_json::from_str(&tauri_standalone_config())
        .expect("tauri.standalone.conf.json should parse");
    let standalone_resources = standalone
        .pointer("/bundle/resources")
        .and_then(serde_json::Value::as_array)
        .expect("standalone bundle.resources should be listed");
    assert!(
        standalone_resources
            .iter()
            .any(|resource| resource.as_str() == Some("ffmpeg/")),
        "standalone/offline SKU may still bundle ffmpeg beside Fixed Version WebView2"
    );

    let app = app_rs();
    assert!(
        app.contains("configure_bundled_ffmpeg")
            && app.contains("ffmpeg/ffmpeg.exe")
            && app.contains("bundled ffmpeg resource missing"),
        "setup must tolerate a missing bundled ffmpeg resource on the regular SKU"
    );
}

#[test]
fn tauri_config_enforces_a_real_csp() {
    let config: serde_json::Value =
        serde_json::from_str(&tauri_config()).expect("tauri.conf.json should parse");
    let csp = config
        .pointer("/app/security/csp")
        .and_then(serde_json::Value::as_object)
        .expect("tauri config should define a directive-map CSP");

    for directive in [
        "default-src",
        "script-src",
        "style-src",
        "img-src",
        "media-src",
        "connect-src",
        "object-src",
    ] {
        assert!(
            csp.contains_key(directive),
            "CSP should define `{directive}`"
        );
    }

    let img_src = csp
        .get("img-src")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let img_tokens: Vec<&str> = img_src.split_whitespace().collect();
    assert_eq!(
        img_tokens,
        vec![
            "'self'",
            "asset:",
            "http://asset.localhost",
            "clipline-img:",
            "http://clipline-img.localhost",
            "data:",
        ],
        "img-src must allow only host-owned origins and data: with zero third-party hosts and no blob:"
    );
    let style_src = csp
        .get("style-src")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        style_src, "'self' 'unsafe-inline'",
        "style-src must not be widened"
    );

    // Pin `useHttpsScheme` unset so WebView2's packaged origin remains `http://tauri.localhost`
    // (matching the unconditional `Access-Control-Allow-Origin` header on `clipline-img`).
    let windows = config
        .get("app")
        .and_then(|v| v.get("windows"))
        .and_then(|v| v.as_array())
        .expect("app.windows array");
    for window in windows {
        assert!(
            window.get("useHttpsScheme").is_none()
                || window.get("useHttpsScheme") == Some(&serde_json::Value::Bool(false)),
            "useHttpsScheme must stay unset/false so packaged origin stays http://tauri.localhost"
        );
    }

    let connect_src = csp
        .get("connect-src")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        connect_src, "'self' ipc: http://ipc.localhost",
        "connect-src must stay limited to self and Tauri IPC"
    );
}

#[test]
fn frontend_reports_webview_readiness_to_native_shell() {
    let app = app_rs();
    let js = main_js();

    assert!(
        app.contains("fn frontend_ready(")
            && app.contains("runtime: crate::ipc::State<RuntimeState>")
            && app.contains("startup_warnings: crate::ipc::State<StartupWarnings>")
            && app.contains("readiness: tauri::State<FrontendReadinessState>")
            && app.contains("startup_warnings.snapshot()")
            && app.contains("runtime.durable_recorder_status_for_replay()")
            && app.contains("frontend_ready,"),
        "Rust shell must expose frontend_ready with generation-scoped readiness and durable status/warning replay"
    );
    assert!(
        app.contains("struct FrontendReadinessState")
            && app.contains("fn arm_frontend_ready_watchdog(")
            && app.contains("watchdog_should_fire(")
            && app.contains("begin_generation("),
        "native shell must track frontend readiness per window generation"
    );
    assert!(
        js.contains("invoke(\"frontend_ready\")")
            && js.contains("Array.isArray(warnings)")
            && js.contains("warnings.join(\" \")"),
        "main.js must report readiness and render queued startup diagnostics"
    );
}

#[test]
fn manual_recorder_start_rechecks_waiting_state_before_emit() {
    let app = app_rs();
    let start_recording = app
        .split_once("fn start_recording(")
        .map(|(_, remainder)| remainder)
        .and_then(|remainder| remainder.split_once("fn stop_recording"))
        .map(|(body, _)| body)
        .expect("find RuntimeState::start_recording body");

    assert!(
        start_recording.contains("else if let Some(status) = self.current_waiting_status()")
            && start_recording.contains("app.emit(\"status\", status)"),
        "manual start must re-check durable Waiting state after releasing the runtime lock"
    );
}

#[test]
fn active_replay_buffer_status_identifies_the_selected_encoder() {
    let js = main_js();
    let update_status = js_function_body(&js, "updateCaptureStatus");

    assert!(
        js.contains("activeEncoderLabel = s.recording ? String(s.encoder || \"\") : \"\";"),
        "the frontend must retain the backend's active encoder label and clear it when recording stops"
    );
    assert!(
        update_status.contains("bufferState.title = state === \"live\" && activeEncoderLabel")
            && update_status.contains("· ${activeEncoderLabel}`")
            && update_status.contains("? \"Stop replay buffer\""),
        "live buffer state retains the encoder and the button tooltip describes its action"
    );
}

#[test]
fn capture_target_icon_is_the_replay_buffer_control() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    assert!(
        html.contains("<button id=\"rail-game\"") && !html.contains("id=\"rail-buffer\""),
        "the capture target icon must replace the redundant buffer rail row"
    );
    for required in [
        "const CAPTURE_MONITOR_ICON",
        "const CAPTURE_REGION_ICON",
        "function captureTargetIcon()",
        "railCaptureTargetIconKey",
        "$(\"rail-game\").addEventListener(\"click\", toggleRecording)",
        "game.classList.toggle(\"active\", state === \"live\")",
        "game.classList.toggle(\"stopped\", state === \"off\" || state === \"blocked\")",
    ] {
        assert!(js.contains(required), "capture control needs `{required}`");
    }
    let active_control = css_rule_body(&css, ".rail-game.active");
    let active_icon = css_rule_body(&css, ".rail-game.active > img,");
    let waiting_control = css_rule_body(&css, ".rail-game.waiting");
    assert!(
        css.contains(".rail-game.stopped::after")
            && css_decl_value(active_control, "box-shadow") == Some("none")
            && css_decl_value(active_icon, "filter")
                .is_some_and(|value| value.contains("drop-shadow"))
            && css_decl_value(waiting_control, "box-shadow") == Some("none")
            && !css.contains(".dot.waiting")
            && !css.contains(".dot.ready"),
        "the unified control must glow only while capturing, stay neutral while waiting, and darken while stopped"
    );

    let render = js_function_body(&js, "renderRailGame");
    let key_check = render
        .find("railCaptureTargetIconKey === iconKey")
        .expect("rail capture icon should memoize its rendered target");
    let rebuild = render
        .find("host.replaceChildren()")
        .expect("rail capture icon renders through replaceChildren");
    assert!(key_check < rebuild, "unchanged capture icons must not be rebuilt");
}

#[test]
fn update_dialog_body_can_drag_frameless_window() {
    let html = index_html();
    let css = styles_css();

    let dialog_start = html
        .find("<dialog id=\"update-dialog\"")
        .expect("update dialog exists");
    let dialog_end = html[dialog_start..]
        .find("</dialog>")
        .map(|offset| dialog_start + offset)
        .expect("update dialog closes");
    let dialog = &html[dialog_start..dialog_end];

    assert!(
        dialog.contains("<div class=\"confirm-body update-dialog-drag\" data-tauri-drag-region>"),
        "the update-available modal needs a non-interactive drag region because it appears over the frameless window on launch"
    );
    assert!(
        !dialog
            .split("class=\"confirm-actions\"")
            .nth(1)
            .unwrap_or_default()
            .contains("data-tauri-drag-region"),
        "update dialog action buttons must stay clickable rather than becoming drag handles"
    );
    assert!(
        css.contains(".update-dialog-drag") && css.contains("cursor: move"),
        "the draggable update dialog body should advertise that it can move the window"
    );
    let js = main_js();
    assert!(
        dialog.contains("<button id=\"update-whats-new\""),
        "the update dialog must link the changelog page instead of inlining truncated notes"
    );
    let install = dialog.find("id=\"update-install\"").expect("install button");
    let cancel = dialog.find("id=\"update-cancel\"").expect("cancel button");
    let whats_new = dialog.find("id=\"update-whats-new\"").expect("what's new button");
    assert!(
        install < cancel && cancel < whats_new,
        "Install stays first in DOM so showModal() focuses the primary action, not the changelog link"
    );
    let listener = js
        .split("$(\"update-whats-new\").addEventListener")
        .nth(1)
        .expect("update-whats-new click listener exists");
    let listener_body = &listener[..listener.find("});").unwrap_or(0)];
    assert!(
        listener_body.contains("invoke(\"open_changelog\")"),
        "the What's new button must invoke the registered changelog command"
    );
}

#[test]
fn elevated_game_hotkey_warning_offers_explicit_restart_once_per_process() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();
    let warning = js_function_body(&js, "maybeWarnElevatedGame");

    for required in [
        "id=\"elevation-dialog\"",
        "id=\"elevation-restart\"",
        "id=\"elevation-cancel\"",
    ] {
        assert!(
            html.contains(required),
            "missing elevated-game UI: {required}"
        );
    }
    assert!(
        js.contains("elevated_hotkeys_blocked")
            && warning.contains("game.process_instance_id")
            && js.contains("warnedElevatedGameProcesses")
            && js.contains("restart_as_administrator")
            && js.contains("restartAsAdministrator")
            && html.contains("Restart as Administrator")
            && html.contains("resets the current rolling replay buffer"),
        "game detection must warn once per process instance and offer an explicit one-launch elevation action"
    );
    assert!(
        css.contains("#elevation-dialog"),
        "the elevation dialog must share the app's in-product modal styling"
    );
    assert!(
        !js.contains("if (ev.target === $(\"elevation-dialog\") && !elevationRestartInFlight)"),
        "backdrop clicks must not dismiss the elevated-game decision"
    );
    assert!(
        js.contains(
            "$(\"elevation-dialog\").addEventListener(\"cancel\", (ev) => {\n  ev.preventDefault();\n});"
        ),
        "Escape must not dismiss the elevated-game decision without an explicit button choice"
    );
}

#[test]
fn administrator_restart_uses_an_exact_parent_handoff() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = app_rs();
    let main = fs::read_to_string(root.join("src/main.rs")).expect("read src/main.rs");
    let windows =
        fs::read_to_string(root.join("src/windows/mod.rs")).expect("read src/windows/mod.rs");
    let ui = main_js();

    assert!(
        app.contains("fn restart_as_administrator")
            && app.contains("crate::windows::launch_elevated_after(std::process::id())")
            && app.contains("restart_as_administrator,"),
        "the shell must expose only the current-executable administrator restart"
    );
    assert!(
        main.contains("wait_for_elevation_parent_from_args"),
        "the elevated child must finish the parent handoff before starting the shell"
    );
    for required in [
        "launch_elevated_after",
        "--clipline-elevated-after",
        "wait_for_elevation_parent_from_args",
        "query_process_identity",
        "\"runas\"",
    ] {
        assert!(
            windows.contains(required),
            "the Windows boundary must retain exact-process handoff primitive {required}"
        );
    }
    assert!(
        ui.contains("restart_as_administrator"),
        "the affirmative UI action must invoke the narrow restart command"
    );
}

#[test]
fn quality_of_life_features_are_wired_through_the_app_shell() {
    let html = index_html();
    let js = main_js();
    let core = player_core_js();
    let css = styles_css();

    assert!(
        html.contains("id=\"set-games-pause-when-empty\"")
            && html.contains("Pause recorder when no game is open")
            && js.contains("pause_when_no_game: false")
            && js.contains("pause_when_no_game: $(\"set-games-pause-when-empty\").checked"),
        "Games settings must persist and expose the opt-in no-game pause policy"
    );
    assert!(
        js.contains("waiting_for_game")
            && js.contains("recorderWaitingForGame")
            && js.contains("classList.toggle(\"waiting\", state === \"waiting\")")
            && js.contains("? \"Stop waiting for a game\""),
        "recorder status must distinguish policy waiting from a manual stop"
    );
    assert!(
        html.contains("id=\"deck-status-action\"")
            && html.contains("id=\"deck-result-actions\"")
            && js.contains("setDeckResultActions")
            && js.contains("copyClipToClipboard(null, exportedClip)")
            && js.contains("revealClipInFolder(exportedClip)")
            && js.contains("openUploadDialog(exportedClip)"),
        "successful exports must offer next steps for the exact new clip"
    );
    assert!(
        html.contains("id=\"fullscreen-toggle\"")
            && js.contains("stageFrame.requestFullscreen()")
            && js.contains("document.exitFullscreen()")
            && js.contains("fullscreenchange")
            && core.contains("toggle-fullscreen")
            && css.contains("#stage-frame:fullscreen"),
        "the review stage must expose and synchronize standard fullscreen playback"
    );
}

fn library_rs() -> String {
    read_src_tree(&["library.rs", "library"])
}

fn library_groups_rs() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/library/groups.rs");
    fs::read_to_string(path).expect("read src/library/groups.rs")
}

fn cloud_rs() -> String {
    read_src_tree(&["cloud.rs", "cloud", "cloud_upload.rs", "cloud_upload"])
}

fn tag_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=\"");
    let start = tag.find(&prefix)? + prefix.len();
    let end = tag[start..].find('"')? + start;
    Some(&tag[start..end])
}

#[test]
fn audio_preview_command_scopes_generated_preview_files() {
    let library = library_rs();

    assert!(
        library.contains("AppHandle")
            && library.contains("allow_audio_preview_asset")
            && library.contains("asset_protocol_scope")
            && library.contains("allow_file(preview"),
        "selected-audio preview MP4s are generated under AppData and must be exact-scoped before the player loads them"
    );
}

#[test]
fn exported_clips_are_scoped_for_immediate_playback() {
    let library = library_rs();
    let export_start = library
        .find("pub async fn export_clip")
        .expect("export_clip command");
    let export_end = library[export_start..]
        .find("\n#[crate::ipc::command]")
        .map(|offset| export_start + offset)
        .unwrap_or(library.len());
    let export_command = &library[export_start..export_end];

    assert!(
        export_command.contains("app: AppHandle")
            && export_command.contains("let scope_root = clips_dir(&media_dir)?")
            && export_command.contains("allow_local_clip_asset(")
            && export_command.contains("Path::new(&exported.path)"),
        "a newly exported MP4 must be exact-scoped before its card can open it without a Library rescan"
    );
}

#[test]
fn audio_sidecar_command_protects_active_media_and_prunes_cache_on_startup() {
    let library = library_rs();
    let app = app_rs();
    assert!(library.contains("pub protected_preview_paths: Vec<String>"));
    assert!(library.contains("prune_audio_preview_cache("));
    assert!(library.contains("touch_audio_preview(final_path)"));
    assert!(app.contains("crate::library::prune_audio_preview_cache_on_startup()"));
}

#[test]
fn audio_sidecar_command_is_the_only_review_audio_generation_contract() {
    let library = library_rs();
    let app = app_rs();
    assert!(library.contains("pub struct PrepareClipAudioSidecarsRequest"));
    assert!(library.contains("pub protected_preview_paths: Vec<String>"));
    assert!(library.contains("pub struct PreparedClipAudioSidecar"));
    assert!(library.contains("pub audio_track_id: String"));
    assert!(library.contains("pub async fn prepare_clip_audio_sidecars"));
    assert!(app.contains("crate::library::prepare_clip_audio_sidecars"));
}

#[test]
fn legacy_audio_preview_code_is_absent() {
    let library = library_rs();
    let app = app_rs();
    let review = review_js();
    for legacy in [
        "pub struct AudioPreviewRequest",
        "pub protected_preview_path: Option<String>",
        "pub async fn preview_clip_audio_tracks",
        "fn preview_clip_audio_tracks_file",
        "fn preview_clip_audio_tracks_file_with_mixer",
        "fn write_audio_preview",
        "fn audio_preview_path(",
        "audio-preview-mix-v4",
        "fn mix_audio_tracks_with_ffmpeg",
    ] {
        assert!(
            !library.contains(legacy),
            "legacy preview code remains: `{legacy}`"
        );
    }
    assert!(!app.contains("crate::library::preview_clip_audio_tracks"));
    assert!(!review.contains("invoke(\"preview_clip_audio_tracks\""));
    let sidecars = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/library/audio_sidecars.rs"),
    )
    .expect("read src/library/audio_sidecars.rs");
    assert!(!sidecars.contains("amix=inputs="));
    assert!(library.contains("remux_with_mixed_audio_track"));
}

#[test]
fn every_confirm_style_dialog_gets_the_shared_dialog_styles() {
    let html = index_html();
    let css = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/styles.css"))
        .expect("read ui/styles.css")
        .replace("\r\n", "\n");
    // The selector list of the shared in-app dialog rule.
    let shared_start = css
        .find("/* ---- in-app confirm dialog")
        .expect("shared dialog rule comment");
    let shared = &css[shared_start..shared_start + css[shared_start..].find('{').unwrap()];
    let mut checked = 0;
    for chunk in html.split("<dialog id=\"").skip(1) {
        let id = &chunk[..chunk.find('"').expect("dialog id ends")];
        let body = &chunk[..chunk.find("</dialog>").expect("dialog closes")];
        if !body.contains("class=\"confirm-body\"") {
            continue;
        }
        checked += 1;
        // Unlisted dialogs fall back to the browser's default dialog look.
        assert!(
            shared.contains(&format!("#{id},\n")) || shared.contains(&format!("#{id} ")),
            "#{id} uses .confirm-body but is missing from the shared dialog style list"
        );
        assert!(
            css.contains(&format!("#{id}::backdrop")),
            "#{id} needs the shared dialog backdrop"
        );
    }
    assert!(checked >= 2, "expected several confirm-style dialogs, found {checked}");
}

#[test]
fn yolomouse_prompt_is_a_one_time_dialog_that_waits_its_turn() {
    let html = index_html();
    let main = main_js();
    let settings = settings_js();
    let app = app_rs();

    for id in [
        "id=\"cursor-overlay-prompt-dialog\"",
        "id=\"cursor-overlay-prompt-enable\"",
        "id=\"cursor-overlay-prompt-decline\"",
        "id=\"cursor-overlay-prompt-error\"",
    ] {
        assert!(html.contains(id), "prompt markup needs {id}");
    }
    assert!(
        main.contains("listen(\"cursor-overlay-prompt\"")
            && main.contains("invoke(\"cursor_overlay_prompt\")"),
        "the dialog follows backend events and re-reads the prompt on boot"
    );
    assert!(
        main.contains("invoke(\"answer_cursor_overlay_prompt\", { enable })"),
        "both answers go to the backend, which makes them final"
    );
    assert!(
        main.contains("observe(dialog, { attributes: true, attributeFilter: [\"open\"] })"),
        "the prompt steps aside when another dialog opens and returns when it closes"
    );
    assert!(
        js_function_body(&main, "syncCursorOverlayPrompt")
            .contains("setCursorOverlayPromptBusy(cursorOverlayPromptAnswering)"),
        "a dialog reopened while an answer is saving keeps its buttons locked"
    );
    assert!(
        js_function_body(&main, "cursorOverlayAnswerNotice")
            .contains("next game, or after you turn recording off and on"),
        "the notice names exactly when a changed choice takes effect"
    );
    assert!(
        settings.contains("settingsIndicatorBaseline = patch(settingsIndicatorBaseline)"),
        "a backend-saved answer must not leave a stale baseline that warns about discarding"
    );
    let sync = js_function_body(&main, "syncCursorOverlayPrompt");
    assert!(
        sync.contains("$(\"first-run-setup\").hidden")
            && sync.contains("document.querySelector(\"dialog[open]\")"),
        "the prompt waits for first-run setup and any other open dialog"
    );
    let cancel = main
        .find("$(\"cursor-overlay-prompt-dialog\").addEventListener(\"cancel\"")
        .map(|start| &main[start..start + 200])
        .expect("Escape handler");
    assert!(
        cancel.contains("answerCursorOverlayPrompt(false)"),
        "Escape answers No so the prompt is never left pending unseen"
    );
    assert!(
        settings.contains("delete out.cursor_overlay_prompt_answered"),
        "the backend-owned flag must not mark the settings form dirty"
    );
    assert!(
        app.contains("cursor_overlay_prompt::answer_cursor_overlay_prompt")
            && app.contains("cursor_overlay_prompt::spawn_cursor_overlay_prompt_watcher"),
        "the commands are registered and the watcher starts with the app"
    );
}

#[test]
fn cursor_overlay_option_is_a_capture_setting_that_defaults_off() {
    let settings = settings_js();
    let html = index_html();
    let settings_root = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/settings/mod.rs"),
    )
    .expect("read src/settings/mod.rs");
    let capture_start = html
        .find("id=\"settings-panel-capture\"")
        .expect("capture settings panel");
    let capture_end = html[capture_start..]
        .find("id=\"settings-panel-games\"")
        .map(|end| capture_start + end)
        .expect("games panel follows capture");
    let capture_panel = &html[capture_start..capture_end];

    assert!(
        capture_panel.contains("data-settings-key=\"record_cursor_overlays\"")
            && capture_panel.contains("id=\"set-record-cursor-overlays\" type=\"checkbox\""),
        "the option belongs in Settings > Capture with a dirty-tracked row"
    );
    assert!(
        capture_panel.contains("YoloMouse"),
        "the row must name the tool whose overlay it records"
    );
    assert!(
        settings.contains("$(\"set-record-cursor-overlays\").checked = !!s.record_cursor_overlays")
            && settings.contains("record_cursor_overlays: $(\"set-record-cursor-overlays\").checked"),
        "the settings form must both render and submit the option"
    );
    assert!(
        settings_root.contains("pub record_cursor_overlays: bool")
            && settings_root.contains("record_cursor_overlays: false"),
        "the option must persist and default to off"
    );
}

#[test]
fn reopen_window_after_update_is_an_option_the_installer_relaunch_honors() {
    let settings = settings_js();
    let html = index_html();
    let settings_root = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/settings/mod.rs"),
    )
    .expect("read src/settings/mod.rs");
    let app_updates = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/updates.rs"),
    )
    .expect("read src/app/updates.rs");

    assert!(
        html.contains("data-settings-key=\"reopen_window_after_update\""),
        "the option needs a settings row so the dirty indicator tracks it"
    );
    assert!(
        settings.contains("$(\"set-reopen-window-after-update\").checked = s.reopen_window_after_update !== false")
            && settings.contains("reopen_window_after_update: $(\"set-reopen-window-after-update\").checked"),
        "the settings form must both render and submit the option"
    );
    assert!(
        settings_root.contains("pub reopen_window_after_update: bool")
            && settings_root.contains("reopen_window_after_update: true"),
        "the option must persist and default to reopening the window"
    );
    assert!(
        app_updates.contains("state.settings().reopen_window_after_update")
            && app_updates.contains("crate::updates::request_window_on_update_relaunch()"),
        "install must consult the option before marking the relaunch"
    );
}

#[test]
fn league_game_type_recording_gate_controls_are_persisted_and_wired() {
    let settings = settings_js();
    let bound_checkbox = js_function_body(&settings, "renderBoundCheckbox");
    let game_plugins_rs = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/game_plugins.rs"),
    )
    .expect("read src/game_plugins.rs");
    let settings_module = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/settings/league.rs"),
    )
    .expect("read src/settings/league.rs");
    let settings_root = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/settings/mod.rs"),
    )
    .expect("read src/settings/mod.rs");
    assert!(
        settings_module.contains("pub struct LeagueModeSettings")
            && settings_module.contains("pub fn has_gate")
            && settings_module.contains("pub fn allows")
            && settings_module.contains("record_unknown")
            && settings_module.contains("record_replay"),
        "league gate settings must expose per-category flags plus the unknown policy"
    );
    assert!(
        settings_root.contains("pub league: LeagueModeSettings")
            && app_rs().contains("fn tick_league_gate")
            && app_rs().contains("LEAGUE_GATE_SKIP_NOTICE"),
        "the runtime must persist league gate settings and resolve the gate per detection"
    );
    assert!(
        settings.contains("var leagueModeSettings = null")
            && settings.contains("function defaultLeagueModeSettings")
            && settings.contains("function readLeagueModeSettingInputs")
            && settings.contains("function updateLeagueModeSetting")
            && settings.contains("data-league-mode-record")
            && settings.contains("record_ranked_solo_duo")
            && settings.contains("record_replay")
            && settings.contains("record_normal")
            && game_plugins_rs.contains("Record game types")
            && game_plugins_rs.contains("Automatic recording is skipped for unchecked game types")
            && settings.contains("league: { ...leagueModeSettings }"),
        "the League settings tab must render per-game-type toggles that survive dialog close and save"
    );
    assert!(
        bound_checkbox.contains("binding.startsWith(\"league.\")")
            && bound_checkbox.contains("input.dataset.leagueModeRecord = key"),
        "the game-type toggles must bind declaratively via league.* inside the League plugin's General tab"
    );
}

#[test]
fn review_player_owns_all_controls() {
    let html = index_html();

    let video_start = html.find("<video").expect("video element exists");
    let video_end = html[video_start..]
        .find('>')
        .map(|offset| video_start + offset)
        .expect("video element closes");
    assert!(
        !html[video_start..=video_end].contains("controls"),
        "the review player must not expose native browser video controls"
    );

    for required in [
        "id=\"play-toggle\"",
        "id=\"seek-back\"",
        "id=\"seek-forward\"",
        "id=\"prev-marker\"",
        "id=\"next-marker\"",
        "id=\"review-more-toggle\"",
        "id=\"review-more-menu\"",
        "id=\"copy-original\"",
        "id=\"keys-open\"",
        "id=\"marker-tooltip\"",
        "id=\"marker-cluster-menu\"",
        "id=\"deck-result-actions\"",
        "id=\"timeline\"",
        "id=\"trim-band\"",
        "id=\"handle-in\"",
        "id=\"handle-out\"",
        "id=\"time-readout\"",
        "id=\"rate-select\"",
        "id=\"mute-toggle\"",
        "id=\"fullscreen-toggle\"",
        "id=\"volume-slider\"",
        "id=\"export-clip\"",
        "id=\"trim-summary\"",
        "id=\"keys-dialog\"",
        "id=\"keys-close\"",
        "id=\"delete-clip\"",
        "id=\"ruler\"",
        "id=\"review-side-rail\"",
        "id=\"review-side-rail-title\"",
        "id=\"review-side-rail-summary\"",
        "id=\"review-side-rail-toggle\"",
        "id=\"review-side-rail-list\"",
        "id=\"game-metadata-panel\"",
        "id=\"game-metadata-fields\"",
        "id=\"trim-mode-toggle\"",
        "id=\"audio-track-panel\"",
        "id=\"audio-track-summary\"",
        "id=\"audio-track-list\"",
        "id=\"open-folder\"",
        "id=\"stage-frame\"",
        "id=\"copy-clip\"",
        "id=\"stage-overlay\"",
        "id=\"memory-usage\"",
        "id=\"memory-children\"",
        "id=\"rail-hotkey\"",
        "id=\"rail-dot\"",
        "id=\"rail-status-text\"",
        "id=\"rail-status\"",
        "id=\"rail-status\" title=\"Start full-session recording\"",
        "id=\"rail-game\"",
        "id=\"rail-save\"",
        "id=\"rail-library-status\"",
        "id=\"rail-clips-count\"",
        "id=\"rail-profile\"",
        "id=\"rail-profile-avatar\"",
        "id=\"rail-profile-name\"",
        "id=\"rail-settings\"",
        "id=\"confirm-dialog\"",
        "id=\"confirm-accept\"",
        "id=\"confirm-cancel\"",
        "id=\"quit-dialog\"",
        "id=\"quit-accept\"",
        "id=\"quit-cancel\"",
        "id=\"update-dialog\"",
        "id=\"update-install\"",
        "id=\"update-cancel\"",
        "id=\"update-whats-new\"",
        "id=\"update-dialog-title\"",
        "id=\"update-dialog-body\"",
        "id=\"settings-page\"",
        "id=\"settings-tabs\"",
        "id=\"set-open-on-startup\"",
        "id=\"set-close-to-tray\"",
        "id=\"set-minimize-to-tray\"",
        "id=\"set-update-channel\"",
        "id=\"set-reopen-window-after-update\"",
        "id=\"check-updates\"",
        "id=\"update-status\"",
        "id=\"set-capture\"",
        "id=\"set-backend\"",
        "id=\"backend-summary\"",
        "id=\"set-output-enabled\"",
        "id=\"set-playback-sources\"",
        "id=\"add-playback-source\"",
        "id=\"set-mic-enabled\"",
        "id=\"set-mic-device\"",
        "id=\"set-mic-volume\"",
        "id=\"mic-volume-summary\"",
        "id=\"set-mic-mono\"",
        "id=\"test-mic\"",
        "id=\"mic-meter-fill\"",
        "id=\"mic-test-status\"",
        "id=\"capture-region-editor\"",
        "id=\"display-map\"",
        "id=\"display-map-inner\"",
        "id=\"region-box\"",
        "id=\"region-display-label\"",
        "id=\"set-region-width\"",
        "id=\"set-region-height\"",
        "id=\"set-region-x\"",
        "id=\"set-region-y\"",
        "id=\"capture-region-menu\"",
        "id=\"region-align-menu\"",
        "id=\"region-display-menu\"",
        "id=\"clip-context-menu\"",
        "id=\"clip-menu-select\"",
        "id=\"clip-menu-play\"",
        "id=\"clip-menu-open-cloud-page\"",
        "id=\"clip-menu-copy-cloud-link\"",
        "id=\"clip-menu-copy\"",
        "id=\"clip-menu-copy-shareable\"",
        "id=\"clip-menu-upload\"",
        "id=\"clip-menu-rename\"",
        "id=\"clip-menu-delete\"",
        "id=\"clip-title-display\"",
        "id=\"rename-clip\"",
        "id=\"clip-title-edit\"",
        "id=\"rename-input\"",
        "id=\"rename-save\"",
        "id=\"rename-cancel\"",
        "id=\"upload-dialog\"",
        "id=\"upload-title\"",
        "id=\"upload-description\"",
        "id=\"upload-visibility\"",
        "id=\"upload-audio-section\"",
        "id=\"upload-audio-list\"",
        "id=\"upload-confirm\"",
        "id=\"upload-cancel\"",
        "id=\"upload-dialog-status\"",
        "id=\"set-buffer\"",
        "id=\"set-encoder\"",
        "id=\"encoder-summary\"",
        "id=\"set-rate-control\"",
        "id=\"rate-control-summary\"",
        "id=\"set-output-resolution\"",
        "id=\"output-resolution-summary\"",
        "id=\"set-replay\"",
        "id=\"replay-summary\"",
        "id=\"replay-scale\"",
        "id=\"set-bitrate\"",
        "id=\"quality-summary\"",
        "id=\"quality-scale\"",
        "id=\"set-fps\"",
        "id=\"fps-summary\"",
        "id=\"fps-scale\"",
        "id=\"recording-mode-basic\"",
        "id=\"recording-mode-advanced\"",
        "id=\"recording-basic-fields\"",
        "id=\"recording-advanced-fields\"",
        "id=\"set-output-width\"",
        "id=\"set-output-height\"",
        "id=\"set-custom-bitrate\"",
        "id=\"set-custom-fps\"",
        "id=\"set-media-dir\"",
        "id=\"choose-media-folder\"",
        "id=\"set-quota\"",
        "id=\"set-auto-delete-when-over-quota\"",
        "id=\"set-replay-disk-enabled\"",
        "id=\"replay-disk-fields\"",
        "id=\"set-replay-disk-dir\"",
        "id=\"choose-replay-cache-folder\"",
        "id=\"set-replay-disk-quota\"",
        "id=\"replay-disk-estimate\"",
        "id=\"set-replay-disk-ack\"",
        "id=\"settings-group-cloud\"",
        "id=\"cloud-connect-fields\"",
        "id=\"cloud-host-url\"",
        "id=\"cloud-username\"",
        "id=\"cloud-password\"",
        "id=\"cloud-http-warning\"",
        "id=\"cloud-connect\"",
        "id=\"cloud-disconnect\"",
        "id=\"cloud-connect-status\"",
        "id=\"cloud-connection-status\"",
        "id=\"cloud-default-visibility\"",
        "id=\"cloud-delete-local-after-upload\"",
        "data-tab=\"games\"",
        "data-section=\"games\"",
        "id=\"set-games-auto-detect\"",
        "id=\"supported-games\"",
        "id=\"custom-games\"",
        "id=\"detect-games\"",
        "id=\"add-custom-game\"",
        "id=\"detected-games-dialog\"",
        "id=\"detected-games-list\"",
        "id=\"add-detected-games\"",
        "id=\"cancel-detected-games\"",
        "id=\"game-window-picker-dialog\"",
        "id=\"refresh-game-windows\"",
        "id=\"game-window-list\"",
        "id=\"game-detection-status\"",
        "id=\"set-hotkey\"",
        "id=\"settings-save\"",
        "id=\"settings-close\"",
    ] {
        assert!(
            html.contains(required),
            "review player is missing required control {required}"
        );
    }

    assert!(
        html.contains("value=\"display_region\""),
        "capture target must expose the display_region mode"
    );
    assert!(!html.contains("set-audio-split-output"));
    assert!(!html.contains("Experimental app audio tracks"));
    assert!(!main_js().contains("split_output_by_process"));
    assert!(html.contains("playback-source-list"));
    assert!(main_js().contains("renderPlaybackSourceRows"));
    assert!(main_js().contains("playback_sources"));
    assert!(
        html.contains("Close to tray")
            && html.contains("Minimize to tray")
            && html.contains("Updates")
            && html.contains("value=\"stable\"")
            && !html.contains("value=\"stable\" disabled")
            && !html.contains("Stable (coming soon)")
            && main_js().contains("close_to_tray")
            && main_js().contains("minimize_to_tray")
            && main_js().contains("update_channel")
            && main_js().contains("check_for_updates")
            && main_js().contains("channel: $(\"set-update-channel\").value")
            && main_js().contains("install_update")
            && main_js().contains("channel: target.channel")
            && main_js().contains("function updateUpToDateStatus(update)")
            && main_js().contains("update.current_version")
            && main_js().contains("update.status || updateUpToDateStatus(update)")
            && main_js().contains("checkForUpdates({ manual: false })")
            && app_rs().contains("tauri_plugin_updater::Builder::new().build()")
            && main_js().contains("minimize_main_window"),
        "general settings must expose and persist tray close/minimize/preview/update behavior"
    );
    assert!(
        main_js().contains("function setSimpleTrimMode(active, { framing = \"marker\", bound = null } = {})")
            && main_js().contains("function applyTimelineEditorPreference(")
            && main_js().contains("PlayerCore.trimEntryRange(")
            && styles_css().contains("#trim-mode-toggle.active"),
        "review timeline must use the simple trim mode"
    );
    // The legacy timeline editor (navigator, zoom buttons, snap toggle) is gone.
    for removed in [
        "set-legacy-timeline-editor",
        "id=\"overview\"",
        "id=\"snap-toggle\"",
        "id=\"zoom-in\"",
        "class=\"nav-row\"",
    ] {
        assert!(!html.contains(removed), "index.html still contains {removed}");
    }
    for removed in ["legacy_timeline_editor", "legacyTimelineEnabled", "toggleSnap", "overviewDrag"] {
        assert!(!main_js().contains(removed), "the UI still references {removed}");
    }
    assert!(!styles_css().contains("legacy-timeline") && !styles_css().contains("#overview"));
    assert!(!html.contains("navigator"), "the shortcuts guide must not mention the navigator");
    // Group review has no Clip toggle, so its timeline must still zoom.
    assert!(main_js().contains("return simpleTrimMode || Boolean(activeGroup());"));
    assert!(main_js().contains("if (!timelineZoomEnabled()) return;"));
    assert!(main_js().contains("if (timelineZoomEnabled()) zoomAtPlayhead(intent.factor);"));
    assert!(
        main_js().contains("requestWindowClose")
            && main_js().contains("confirmQuit")
            && main_js().contains("close_to_tray === false")
            && styles_css().contains("#quit-dialog"),
        "the window close button must confirm before quitting when Close to tray is disabled"
    );
    assert!(
        !html.contains(">primary monitor<")
            && main_js().contains("renderCaptureTargetSelect")
            && main_js().contains("displayCaptureValue")
            && main_js().contains("display:")
            && html.contains(">Set region<")
            && main_js().find("displayCaptureValue").unwrap()
                < main_js().find("region.value = \"display_region\"").unwrap(),
        "capture target must list available displays before the display-region option"
    );
    assert!(
        !html.contains("value=\"window_title\"") && !html.contains("id=\"set-window\""),
        "manual window-title capture was replaced by custom game detection"
    );
    assert!(
        html.contains("data-replay-preset=\"30\"")
            && html.contains("data-replay-preset=\"60\"")
            && html.contains("data-replay-preset=\"120\""),
        "recording tab must expose quick save-length presets up to two minutes"
    );
    assert!(
        !html.contains("data-replay-preset=\"300\""),
        "save length must not expose presets beyond two minutes"
    );
    let replay_start = html
        .find("id=\"set-replay\"")
        .expect("replay control exists");
    let replay_tag_end = html[replay_start..]
        .find('>')
        .map(|offset| replay_start + offset)
        .expect("replay control tag closes");
    assert!(
        html[replay_start..=replay_tag_end].contains("max=\"120\""),
        "save length slider must stop at two minutes"
    );
    let fps_start = html.find("id=\"set-fps\"").expect("fps control exists");
    let fps_tag_end = html[fps_start..]
        .find('>')
        .map(|offset| fps_start + offset)
        .expect("fps control tag closes");
    assert!(
        html[fps_start..=fps_tag_end].contains("type=\"range\""),
        "smoothness must be a slider, not a dropdown"
    );
    assert!(
        html.contains("data-settings-key=\"video_rate_control\"")
            && main_js().contains("video_rate_control")
            && main_js().contains("normalizeVideoRateControl"),
        "recording tab must expose and persist variable/constant rate control"
    );
    assert!(
        html.contains("data-settings-key=\"advanced_recording\"")
            && main_js().contains("advanced_recording")
            && main_js().contains("syncRecordingModeFields"),
        "recording tab must expose and persist advanced exact recording controls"
    );
    assert!(
        html.contains("id=\"hotkey-status\""),
        "hotkeys page must expose recorder status text"
    );
    let hotkey_start = html.find("id=\"set-hotkey\"").expect("hotkey input exists");
    let hotkey_tag_end = html[hotkey_start..]
        .find('>')
        .map(|offset| hotkey_start + offset)
        .expect("hotkey input tag closes");
    assert!(
        html[hotkey_start..=hotkey_tag_end].contains("readonly"),
        "hotkey input must record shortcuts instead of accepting free text"
    );
    let media_dir_start = html
        .find("id=\"set-media-dir\"")
        .expect("media folder input exists");
    let media_dir_tag_end = html[media_dir_start..]
        .find('>')
        .map(|offset| media_dir_start + offset)
        .expect("media folder input tag closes");
    assert!(
        html[media_dir_start..=media_dir_tag_end].contains("readonly"),
        "media folder should be chosen with the native folder picker"
    );
    assert!(
        html.contains("Choose Folder"),
        "storage settings must expose a native-folder-picker action"
    );
    assert!(
        html.contains("Disk replay buffer (advanced)")
            && html.contains("Only turn this on if you know what you're doing")
            && html.contains("can add significant SSD wear")
            && html.contains(
                "I understand this continuously writes to disk and can shorten SSD life."
            ),
        "disk replay buffer settings must carry explicit advanced SSD-wear warnings"
    );
    assert!(
        html.contains(">Cloud<")
            && html.contains("I understand my password will be sent without TLS to")
            && html.contains("id=\"cloud-http-confirm\"")
            && html.contains("id=\"cloud-http-origin\"")
            && main_js().contains("cloud_connect")
            && main_js().contains("cloud_disconnect")
            && main_js().contains("function cloudInsecureHttpOrigin(")
            && main_js().contains("CloudCore.plainHttpConfirmed(")
            && main_js().contains("plain_http_confirmed: plainHttpConfirmed")
            && main_js().contains("if (plainHttpOrigin && !plainHttpConfirmed)")
            && main_js().contains("confirm.checked = false")
            && !main_js().contains("plain_http_confirmed: cloudHostUsesInsecureHttp()")
            && main_js().contains(
                "$(\"cloud-host-url\").addEventListener(\"input\", syncCloudHttpWarning)"
            )
            && main_js().contains(
                "$(\"cloud-host-url\").value = connected ? \"\" : cloud.host_url || \"\""
            )
            && main_js().contains(
                "$(\"cloud-username\").value = connected ? \"\" : cloud.connected_username || \"\""
            )
            && main_js().contains("$(\"cloud-connect-fields\").hidden = connected")
            && main_js().contains("$(\"cloud-connect\").hidden = connected")
            && main_js().contains("$(\"cloud-disconnect\").hidden = !connected")
            && main_js().contains("upload_clip_to_cloud")
            && main_js().contains("function openUploadDialog(clip)")
            && main_js().contains("title: request.title || clipUploadDefaultTitle(clip)")
            && main_js().contains("visibility: request.visibility || cloudSettings().default_visibility || DEFAULT_UPLOAD_VISIBILITY")
            && main_js().contains("const DEFAULT_UPLOAD_VISIBILITY = \"unlisted\"")
            && !html.contains("id=\"cloud-auto-upload-rules\"")
            && html.contains("id=\"upload-dialog\"")
            && html.contains("id=\"upload-title\"")
            && html.contains("id=\"upload-description\"")
            && html.contains("maxlength=\"5000\"")
            && !html.contains("Not supported by Clipline Cloud yet")
            && !main_js().contains("Descriptions are not supported by Clipline Cloud yet.")
            && main_js().contains("description: request.description || null")
            && html.contains("id=\"upload-visibility\"")
            && html.contains("id=\"upload-audio-section\"")
            && html.contains("id=\"upload-audio-list\"")
            && main_js().contains("function clipAudioTracks(clip = currentClip)")
            && main_js().contains("function renderAudioTrackPanel()")
            && main_js().contains("function requestSelectedAudioPreview()")
            && main_js().contains("prepare_clip_audio_sidecars")
            && main_js().contains("function renderUploadAudioTracks(clip = uploadDialogClip)")
            && main_js().contains("audioTrackIds: request.audioTrackIds || null")
            && !main_js().contains("video.audioTracks")
            && !main_js().contains("applyNativeAudioTrackSelection")
            && main_js().contains("audio-track-label")
            && styles_css().contains(".audio-track-panel")
            && styles_css().contains(".audio-track-row")
            && styles_css().contains(".audio-track-label")
            && styles_css().contains(".upload-audio-section[hidden] { display: none; }")
            && main_js().contains("listen(\"cloud-upload-progress\"")
            && main_js().contains("invoke(\"copy_text_to_clipboard\", { text: record.remote_url })")
            && main_js().contains("syncUploadClipButton();")
            && main_js().contains("Connect Clipline Cloud before uploading.")
            && main_js().contains("function clipCloudVisibility(record)")
            && main_js().contains("CLOUD_VISIBILITY_ICONS")
            && main_js().contains("clip-cloud-visibility")
            && !main_js().contains(" · cloud:")
            && app_rs().contains("crate::cloud::cloud_connect")
            && app_rs().contains("crate::cloud::upload_clip_to_cloud")
            && app_rs().contains("crate::cloud::sync_cloud_clip_status")
            && app_rs().contains("crate::library::prepare_clip_audio_sidecars")
            && main_js().contains("sync_cloud_clip_status")
            && main_js().contains("result.truncated")
            && main_js().contains("first 10,000 unique cloud clips")
            && styles_css().contains(".cloud-connect-grid")
            && styles_css().contains(".cloud-connect-fields")
            && styles_css().contains(".cloud-connect-fields[hidden] { display: none; }")
            && styles_css().contains(".cloud-http-warning")
            && styles_css().contains(".cloud-http-warning input")
            && styles_css().contains(".cloud-http-warning span")
            && styles_css().contains("word-break: break-all")
            && styles_css().contains(".cloud-http-warning[hidden] { display: none; }")
            && styles_css().contains(".clip-cloud-visibility.public")
            && styles_css().contains(".clip-cloud-visibility.unlisted")
            && styles_css().contains(".clip-cloud-visibility.private")
            && styles_css().contains(".clip .clip-title")
            && styles_css().contains(".review-head .clip-title")
            && styles_css().contains("#upload-dialog")
            && html.contains("id=\"upload-clip\"")
            && styles_css().contains(".review-actions .icon-button.uploaded"),
        "cloud settings, upload controls, and per-clip visibility icons must stay wired"
    );
    assert!(
        html.contains(">Games<") && html.contains("Add Custom Game"),
        "settings must expose the Games tab and custom game action"
    );
    assert!(
        html.contains(">Supported games<")
            && html.contains("Loading supported games...")
            && !html.contains(">Game plugins<")
            && !html.contains("loading game plugins..."),
        "Settings > Games must name built-in integrations as supported games"
    );
    assert!(
        main_js().contains("gameRecordingModeControl")
            && main_js().contains("custom-game-recording-mode")
            && main_js().contains("recording_mode")
            && main_js().contains("replays_only")
            && main_js().contains("full_session")
            && styles_css().contains(".custom-game-mode"),
        "custom games must expose and persist per-game recording mode choices"
    );
    assert!(
        styles_css().contains("max-height: clamp(180px, calc(100vh - 360px), 460px);")
            && styles_css().contains("overflow-y: auto;")
            && styles_css().contains(
                "grid-template-columns: auto auto minmax(0, 1fr) minmax(220px, 320px) auto;"
            )
            && styles_css().contains(".custom-game-mode {\n  grid-column: auto;")
            && main_js().contains(
                "row.append(enabled, icon, meta, gameRecordingModeControl(game, index), remove);"
            ),
        "custom games list must scroll independently and keep recording mode on the right side"
    );
    assert!(
        main_js().contains("await invoke(\"list_game_plugins\")")
            && main_js().contains("renderGamePlugins")
            && main_js().contains("gamePluginSettings")
            && main_js().contains("plugin.presentation")
            && main_js().contains("games.plugins")
            && main_js().contains("dataset.gamePluginEnabled")
            && main_js().contains("game-plugin-mode-")
            && main_js().contains("normalizeGamePluginId")
            && main_js().contains("Takes priority over matching custom games.")
            && !main_js().contains("check_game_plugin_package")
            && !main_js().contains("update_game_plugin_package")
            && !main_js().contains("reinstall_game_plugin_package")
            && !main_js().contains("reset_game_plugin_to_seed")
            && !main_js().contains("plugin.latest_version")
            && !main_js().contains("plugin.latest_source_label")
            && !main_js().contains("dataset.gamePluginAction")
            && !styles_css().contains(".game-plugin-actions")
            && styles_css().contains(".game-profile-mode"),
        "supported games must render from backend profiles without package install/update actions"
    );
    let game_plugins_rs = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/game_plugins.rs"),
    )
    .expect("read src/game_plugins.rs");
    assert!(
        main_js().contains("function defaultGamePluginReviewSettings")
            && main_js().contains("function normalizeGamePluginReviewSettings")
            && main_js().contains("plugin.default_review")
            && main_js().contains("function renderGamePluginSettingsButton")
            && main_js().contains("function showGamePluginSettingsDialog")
            && main_js().contains("function hideGamePluginSettingsDialog")
            && main_js().contains("function renderGamePluginSettingsDialog")
            && main_js().contains("function renderDeclarativeSettingsTab")
            && main_js().contains("const HOST_SETTINGS_WORKFLOWS")
            && main_js().contains("const HOST_STATUS_PROVIDERS")
            && !main_js().contains("const GAME_PLUGIN_SETTINGS_TAB_DEFINITIONS")
            && !main_js().contains("function renderOsuAccountSettingsTab")
            && !main_js().contains("function renderOsuPlaysSettingsTab")
            && !main_js().contains("function renderCs2GsiSettingsTab")
            && game_plugins_rs.contains("Your events")
            && game_plugins_rs.contains("Team fights")
            && game_plugins_rs.contains("Map events")
            && game_plugins_rs.contains("Your markers")
            && game_plugins_rs.contains("Map markers")
            && game_plugins_rs.contains("Show League match details")
            && game_plugins_rs.contains("Use your own osu! OAuth app")
            && game_plugins_rs.contains("Test osu! API connection")
            && game_plugins_rs.contains(
                "Recent submitted plays are fetched after a full-session recording is saved."
            )
            && game_plugins_rs.contains("Some plays may be missing")
            && !main_js().contains("Enhanced review view")
            && main_js().contains("data-game-plugin-review-enabled")
            && main_js().contains("data-game-plugin-review-setting")
            && game_plugins_rs.contains("match_events")
            && game_plugins_rs.contains("timeline_markers")
            && game_plugins_rs.contains("osu_account")
            && game_plugins_rs.contains("osu_plays")
            && game_plugins_rs.contains("team_kills")
            && game_plugins_rs.contains("enemy_deaths")
            && main_js().contains("PlayerCore.reviewMatchEventMarkers")
            && main_js().contains("PlayerCore.reviewTimelineMarkers")
            && index_html().contains("id=\"game-plugin-settings-dialog\"")
            && index_html().contains("id=\"game-plugin-settings-tabs\"")
            && !index_html().contains("data-game-plugin-settings-tab=\"osu_account\"")
            && !index_html().contains("data-game-plugin-settings-tab=\"cs2_gsi\"")
            && main_js().matches("game-plugin-settings-dialog").count() >= 2
            && styles_css().contains(".game-profile-settings")
            && styles_css().contains(".game-plugin-settings-dialog")
            && styles_css().contains(".game-plugin-settings-tabs")
            && styles_css().contains(".game-plugin-settings-tabs .tab[hidden]")
            && styles_css().contains(".game-plugin-settings-body")
            && styles_css().contains(".game-review-master-card")
            && styles_css().contains(".game-review-option-group")
            && styles_css().contains(".game-review-option-list")
            && styles_css().contains(".osu-account-panel")
            && styles_css().contains(".osu-play-settings-list")
            && styles_css().contains("align-items: start")
            && styles_css().contains("align-content: start")
            && !main_js().contains("is_timeline_marker"),
        "supported games must expose declarative settings tabs backed by manifest descriptors and scoped host workflows"
    );
    let settings = settings_js();
    let render_games = js_function_body(&settings, "renderGamePlugins");    assert!(
        render_games.contains("empty.textContent = \"No supported games available\"")
            && !render_games.contains("not installed")
            && !render_games.contains("repair available")
            && !render_games.contains("Package is current"),
        "Settings > Games copy should describe built-in supported games, not installable packages"
    );
    assert!(
        !app_rs().contains("check_game_plugin_package")
            && !app_rs().contains("update_game_plugin_package")
            && !app_rs().contains("reinstall_game_plugin_package")
            && !app_rs().contains("reset_game_plugin_to_seed")
            && !app_rs().contains("seed_bundled_plugins")
            && !app_rs().contains("plugin_install_root"),
        "Clipline should not expose installable game package commands"
    );
    assert!(
        main_js().contains("function pluginPresentationForClip(clip)")
            && main_js().contains("function clipGalleryCardPreview(clip, kind, fallbackTitle)")
            && main_js().contains("function renderReviewSideRail")
            && player_core_js().contains("const gameEventRailItem =")
            && main_js().contains("game-event-duel")
            && main_js().contains("game-event-actor-event")
            && main_js().contains("game-event-objective-icon")
            && !main_js().contains("game-event-objective-label")
            && main_js().contains("game-event-portrait")
            && main_js().contains("game-event-kind-icon")
            && main_js().contains("function syncGameEventRail")
            && main_js().contains("function setGameEventRailCollapsed")
            && main_js().contains("function selectGameEvent")
            && main_js().contains("function clearGameEventSelection")
            && main_js().contains("gameEventActiveIndex")
            && main_js().contains("keepGameEventSelection")
            && main_js().contains("gameEventRailCollapsed")
            && main_js().contains("event-rail-collapsed")
            && main_js().contains("review-side-rail-toggle\").addEventListener(\"click\"")
            && main_js().contains("setGameEventRailCollapsed(!gameEventRailCollapsed)")
            && main_js().contains("syncGameEventRail(video.currentTime || 0, { force: true })")
            && main_js().contains("function renderGameMetadataPanel")
            && main_js().contains("function clipPlays(clip = currentClip)")
            && main_js().contains("function renderPlayBlocks")
            && main_js().contains("function syncGamePlayRail")
            && main_js().contains("function renderMetadataIconList(group)")
            && main_js().contains("group.type === \"icon_strip\"")
            && main_js().contains("PlayerCore.resolveMetadataGroups(")
            && main_js().contains("PlayerCore.resolveReviewRail(")
            && main_js().contains("presentation.event_rail")
            && main_js().contains("presentation.metadata_panel")
            && main_js().contains("resolveGalleryCard")
            && main_js().contains("playActiveIndex")
            && main_js().contains("data-game-play-index")
            && main_js().contains("data_dragon: presentation && presentation.data_dragon")
            && main_js().contains("data-game-event-index")
            && player_core_js().contains("gallery.summary === \"osu_set_plays\"")
            && player_core_js().contains("titlePolicy === \"osu_session_summary\"")
            && player_core_js().contains("gallery.summary === \"player_summary_kda\"")
            && player_core_js().contains("titlePolicy === \"summary_for_full_session\"")
            && player_core_js().contains("playerSummaryStatsLabel")
            && player_core_js().contains("type === \"cs_per_min\"")
            && main_js().contains("const cardPreview = clipGalleryCardPreview(c, kind, fallbackTitle)")
            && main_js().contains("cardPreview.titleSource === \"summary\"")
            && main_js().contains("cardPreview.icon")
            && styles_css().contains(".card-game-ico.portrait")
            && styles_css().contains(".game-metadata-icons.layout-stack")
            && styles_css().contains(".game-metadata-icons.layout-row")
            && player_core_js().contains("const dataDragonAsset =")
            && !player_core_js().contains("dataDragonChampionSquareAsset")
            && !player_core_js().contains("dataDragonSummonerSpellAsset")
            && !player_core_js().contains("dataDragonItemAsset")
            && player_core_js().contains("const clipName = clip && typeof clip.name === \"string\" ? clip.name.trim() : \"\"")
            && player_core_js().contains("const customTitle = clip && typeof clip.title === \"string\" ? clip.title.trim() : \"\"")
            && player_core_js().contains("const clipDisplayTitle = customTitle || clipName.replace")
            && player_core_js().contains("titlePolicy === \"clip\" || (titlePolicy === \"osu_session_summary\" && kind !== \"session\")")
            && player_core_js().contains("const clipTitle = usesClipTitle && clipDisplayTitle ? clipDisplayTitle : fallback")
            && player_core_js().contains("const markerRailConfig =")
            && main_js().contains("detail.className = \"game-meta\"")
            && main_js().contains("if (cardPreview.summary && !cardTitleUsesSummary)")
            && main_js().contains("const titleInfo = resolveClipCardTitle(c, { kind, cardPreview, duration })")
            && main_js().contains("time: GalleryCardCore.leadLabel(c.modified_unix, titleInfo.source)")
            && main_js().contains("else if (!cardPreview.summary && digest) infoParts.push(digest)")
            && !main_js().contains("LEAGUE_OF_LEGENDS_ID")
            && !main_js().contains("isLeagueClip")
            && !main_js().contains("function renderGamePanel")
            && index_html().contains("aria-controls=\"review-side-rail-list\"")
            && index_html().contains("id=\"review-side-rail\"")
            && !index_html().contains("id=\"game-play-rail\"")
            && index_html().contains("id=\"play-block-layer\"")
            && styles_css().contains(".play-block-layer")
            && styles_css().contains(".play-block")
            && styles_css().contains(".game-play-rail")
            && styles_css().contains(".review-body.has-event-rail.event-rail-collapsed")
            && styles_css().contains(".game-event-rail-tab")
            && styles_css().contains(".game-event-row-friendly")
            && styles_css().contains(".game-event-row-enemy")
            && styles_css().contains(".game-event-rail ol button.game-event-row-friendly")
            && styles_css().contains(".game-event-rail ol button.game-event-row-enemy")
            && styles_css().contains(".game-event-rail .game-event-objective-icon")
            && styles_css().contains("grid-column: 4;")
            && styles_css().contains("grid-template-columns: 38px minmax(46px, 1fr) 34px minmax(46px, 1fr);")
            && styles_css().contains(".game-event-rail ol button.game-event-duel .game-event-kind-icon")
            && styles_css().contains("width: 34px;\n  height: 34px;\n  overflow: visible;")
            && !styles_css().contains("align-self: start;\n  margin-top: 7px;")
            && !styles_css().contains(".game-event-rail ol button.marker-kill .game-event-kind-icon img")
            && !styles_css().contains(".game-event-rail ol button.marker-death .game-event-kind-icon img")
            && styles_css().contains("border: 0;\n  border-radius: 0;\n  background: transparent;")
            && styles_css().contains("filter: drop-shadow(0 1px 1px rgba(var(--scrim-a-rgb), 0.9));")
            && styles_css().contains(".game-event-name")
            && styles_css().contains(".game-event-rail:hover .game-event-rail-tab")
            && styles_css().contains("--game-event-rail-pad: 10px;")
            && styles_css().contains("left: 0;")
            && !styles_css().contains("left: var(--game-event-rail-pad);")
            && styles_css().contains("top: 50%;")
            && styles_css().contains("transform: translate(-100%, -50%)")
            && styles_css().contains(".game-event-rail::before")
            && styles_css().contains("left: -34px;")
            && styles_css().contains("height: 72px;")
            && styles_css().contains("pointer-events: auto;")
            && styles_css().contains("transition: opacity 120ms ease, background 120ms ease;")
            && styles_css().contains(".game-event-rail-tab:active")
            && !styles_css().contains("translate(calc(-100% + 8px), -50%)")
            && !styles_css().contains("transition: opacity 120ms ease, transform")
            && styles_css().contains("padding: var(--game-event-rail-pad);")
            && styles_css().contains(".game-event-rail.is-collapsed")
            && index_html().contains(
                "<svg class=\"i-collapse\" viewBox=\"0 0 24 24\"><path d=\"M8.6 16.6 10 18l6-6-6-6-1.4 1.4 4.6 4.6-4.6 4.6z\"/></svg>"
            )
            && index_html().contains(
                "<svg class=\"i-expand\" viewBox=\"0 0 24 24\"><path d=\"M15.4 7.4 14 6l-6 6 6 6 1.4-1.4L10.8 12l4.6-4.6z\"/></svg>"
            )
            && styles_css().contains(".clip .game-meta"),
        "plugin-driven game rows must keep League title/KDA behavior and render right-side events plus declarative bottom metadata"
    );
    assert!(
        !index_html().contains("game-profile planned"),
        "planned game cards should not sit in static HTML where renderGamePlugins wipes them"
    );

    // Settings is a page in the main pane now, not a sidebar fold.
    assert!(
        !html.contains("settings-fold"),
        "the sidebar settings fold was replaced by #settings-page"
    );
    // Reversed (2026-06-12, PR #5): the footer now carries an explicit Close
    // button after Save, replacing the earlier "close only from the rail" rule.
    let settings_save = html
        .find("id=\"settings-save\"")
        .expect("settings save button");
    let settings_close = html
        .find("id=\"settings-close\"")
        .expect("settings close button");
    assert!(
        settings_save < settings_close,
        "Close must come after Save in the footer markup"
    );

    // Removed on purpose (2026-06-12): clicking the active library row again
    // closes the clip; the new copy affordance must not revive the old path-only id.
    for gone in [
        "id=\"copy-path\"",
        "id=\"close-review\"",
        "id=\"focus-toggle\"",
    ] {
        assert!(
            !html.contains(gone),
            "{gone} was removed from the header — do not reintroduce it"
        );
    }
    let upload_clip = html.find("id=\"upload-clip\"").expect("upload clip button");
    let open_folder = html.find("id=\"open-folder\"").expect("open folder button");
    let copy_clip = html.find("id=\"copy-clip\"").expect("copy clip button");
    let delete_clip = html.find("id=\"delete-clip\"").expect("delete clip button");
    let more_toggle = html.find("id=\"review-more-toggle\"").expect("overflow toggle");
    let more_menu = html.find("id=\"review-more-menu\"").expect("overflow menu");
    assert!(
        upload_clip < copy_clip && copy_clip < more_toggle && more_toggle < more_menu,
        "the labeled Copy to share button sits before the overflow control"
    );
    assert!(
        more_menu < open_folder && open_folder < delete_clip,
        "Show in folder and the destructive Delete live inside the overflow menu, Delete last"
    );

    // Conventional ordering: transport glued to the stage, timeline below it.
    let transport = html.find("id=\"play-toggle\"").expect("play toggle");
    let timeline = html.find("id=\"timeline\"").expect("timeline");
    assert!(
        transport < timeline,
        "transport row must precede the timeline in the deck"
    );
    assert!(
        styles_css().contains(".stage-frame")
            && styles_css().contains("object-fit: contain")
            && main_js().contains("updateStageFrame"),
        "the review stage must size an aspect-locked frame around the video"
    );
    // Icon buttons carry SVG icons; text labels are a regression.
    for id in [
        "id=\"play-toggle\"",
        "id=\"seek-back\"",
        "id=\"seek-forward\"",
        "id=\"prev-marker\"",
        "id=\"next-marker\"",
        "id=\"mute-toggle\"",
        "id=\"fullscreen-toggle\"",
        "id=\"upload-clip\"",
        "id=\"copy-clip\"",
        "id=\"review-more-toggle\"",
        "id=\"rail-save\"",
        "id=\"rail-settings\"",
        "id=\"export-clip\"",
    ] {
        let start = html.find(id).expect("transport button exists");
        let body_end = html[start..]
            .find("</button>")
            .map(|o| start + o)
            .expect("button closes");
        assert!(
            html[start..body_end].contains("<svg"),
            "{id} must render an SVG icon, not a text label"
        );
    }
    // Overflow actions are words, not icons: a menu of unlabeled glyphs is a guessing game.
    for (id, label) in [
        ("open-folder", "Show in folder"),
        ("copy-original", "Copy original file"),
        ("delete-clip", "Delete…"),
    ] {
        let start = html.find(&format!("id=\"{id}\"")).expect("menu item exists");
        let end = html[start..].find("</button>").map(|o| start + o).expect("item closes");
        let item = &html[start..end];
        assert!(
            item.contains("role=\"menuitem\"") && item.ends_with(label),
            "#{id} must be a labelled menu item reading \"{label}\""
        );
    }
}

#[test]
fn custom_game_ids_use_a_reserved_namespace_and_migrated_icons_do_not_become_plugins() {
    let js = main_js();

    assert!(
        js.contains("return `custom-${slug}-${Date.now()}`")
            && js.contains("for (const plugin of gamePlugins) usedIds.add(plugin.id)"),
        "new custom games must stay in the custom namespace and reserve catalog ids"
    );
    assert!(
        js.contains("function customGameForRecordedGame(recordedGame)")
            && js.contains("custom.name === recordedGame.name")
            && js.contains("custom.legacy_ids.includes(recordedGame.id)")
            && js.contains("if (clip && customGameForRecordedGame(clip.game)) return null"),
        "historical collision aliases must retain custom icons without enabling plugin presentation"
    );
}

#[test]
fn resolved_recorder_media_root_updates_library_and_playback_scope() {
    let app = app_rs();
    let library = library_rs();

    assert!(
        app.contains("Event::MediaRootResolved")
            && app.contains("StorageSettings>()")
            && app.contains("set_media_dir")
            && library.contains("allow_local_clip_asset")
            && library.contains("allow_file")
            && app.contains("service::prepare_writable_media_directory(&media_dir)?"),
        "recorder fallback must publish the actual media root and Library results must exact-scope playback files"
    );
}

#[test]
fn renderer_filesystem_authority_is_exact_and_backend_owned() {
    let app = app_rs();
    let cloud = cloud_rs();
    let library = library_rs();
    let settings_js = settings_js();
    let config_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(config_path).unwrap()).unwrap();
    let static_scope = config["app"]["security"]["assetProtocol"]["scope"]
        .as_array()
        .expect("asset protocol scope array");

    assert!(
        static_scope.is_empty(),
        "asset scope must be granted per validated file"
    );
    assert!(!app.contains(".allow_directory("));
    assert!(!cloud.contains(".allow_directory("));
    assert!(library.contains(".allow_file("));
    assert!(cloud.contains(".allow_file("));
    assert!(app.contains("NativeMediaFolderAuthorization"));
    assert!(app.contains("validate_change(&old_media_dir, &media_dir)"));
    assert!(app.contains("fn extract_window_icon(process_id: u32)"));
    assert!(app.contains("crate::games::list_game_windows()"));
    assert!(settings_js.contains("processId: win.process_id"));
    assert!(!settings_js.contains("exePath: win.exe_path"));
}

#[test]
fn local_library_refresh_rejects_stale_snapshots_and_reports_event_errors() {
    let app_core = read_ui_js("app-core.js");
    let library = library_js();
    let review = review_js();
    let main = read_ui_js("main.js");
    let refresh_clips = js_function_body(&library, "refreshClips");

    assert!(
        app_core.contains("var localClipsRequestGate = CloudCore.createRequestGate();"),
        "local Library reads need a latest-request generation gate"
    );
    assert!(
        read_ui_js("feedback.js").contains("source && visibleErrorSource !== source"),
        "the UI must remember which visible error belongs to a partial Library scan"
    );
    for required in [
        "const request = localClipsRequestGate.begin(\"local-library\");",
        "isForegroundWorkCurrent(lifecycleWork)",
        "localClipsRequestGate.isCurrent(request, \"local-library\")",
        "if (!isCurrent()) return false;",
        "result = await invoke(\"list_clips\");",
        "freshClips = Array.isArray(result.clips) ? result.clips : [];",
        "applyLocalLibraryWarnings(result.warnings);",
        "clipsCache = freshClips;",
    ] {
        assert!(
            refresh_clips.contains(required),
            "refreshClips must arbitrate snapshots with `{required}`"
        );
    }
    assert!(
        refresh_clips.find("if (!isCurrent()) return false;")
            < refresh_clips.find("applyLocalLibraryWarnings(result.warnings);")
            && refresh_clips.find("applyLocalLibraryWarnings(result.warnings);")
                < refresh_clips.find("clipsCache = freshClips;"),
        "a stale response must be rejected before it mutates warnings or the local cache"
    );
    let apply_warnings = js_function_body(&library, "applyLocalLibraryWarnings");
    for required in [
        "clearError(\"local-library\");",
        "const localLibraryWarning = normalized.join(\" \");",
        "setError(localLibraryWarning,",
        "source: \"local-library\"",
    ] {
        assert!(
            apply_warnings.contains(required),
            "Library warnings must use safe, scoped notice handling: `{required}`"
        );
    }
    assert!(
        library.contains("function invalidateLocalClipsRefresh()")
            && js_function_body(&library, "replaceClipInCache")
                .contains("invalidateLocalClipsRefresh();")
            && js_function_body(&review, "applyDeletion")
                .contains("invalidateLocalClipsRefresh();")
            && review.matches("invalidateLocalClipsRefresh();").count() >= 2,
        "rename, delete, and export cache mutations must invalidate older snapshots"
    );
    assert!(
        main.contains("function requestRefresh()")
            && main.contains("refresh().catch((error) => {")
            && main.contains("listen(\"saved\"")
            && main.contains("listen(\"osu-enrichment-updated\"")
            && main.matches("requestRefresh();").count() >= 2,
        "fire-and-forget event refreshes must catch and surface current failures"
    );
}

#[test]
fn cloud_upload_completion_preserves_equivalent_paths_and_reports_local_deletion() {
    let library = library_js();
    let cloud = read_ui_js("cloud.js");
    let native_library = library_rs();
    let app = app_rs();
    let refresh_clips = js_function_body(&library, "refreshClips");
    let upload = js_function_body(&cloud, "uploadClipToCloud");

    assert!(
        upload.contains("setNotice(\"Cloud upload started\", { transient: true });")
            && upload.contains("const uploadStatus = result?.record?.upload_status || \"\";")
            && upload
                .contains("[\"uploaded_private\", \"uploaded_public\"].includes(uploadStatus)")
            && upload.contains("? \"Uploaded — processing\"")
            && upload.contains("const completionParts = [\"Cloud upload finished\"];")
            && upload.contains("completionParts.push(\"local copy deleted\");")
            && upload.contains("? completionParts.join(\" · \")"),
        "cloud uploads must distinguish remote processing from completed uploads"
    );

    assert!(
        refresh_clips
            .contains("PlayerCore.sameClipPath(clip.path, currentPath)"),
        "post-upload Library refreshes must preserve reviews across equivalent Windows path spellings"
    );
    assert!(
        !refresh_clips.contains("clip.path === currentPath"),
        "active clip reconciliation must not use raw path-string equality"
    );
    let review = review_js();
    let apply_deletion = js_function_body(&review, "applyDeletion");
    assert!(
        apply_deletion.contains("GalleryWindowCore.clipPathKey")
            && !apply_deletion.contains("removed.has(currentClip.path)")
            && !apply_deletion.contains("removed.has(clip.path)"),
        "deleting the preserved Review path must also evict an equivalent cached Windows path"
    );
    assert!(
        refresh_clips.contains("currentClip = { ...fresh, path: currentPath };"),
        "Library reconciliation must preserve the active path spelling while merging fresh metadata"
    );

    let refresh = upload
        .find("const refreshCompleted = await refresh();")
        .expect("cloud upload completion refreshes the authoritative local Library");
    let feedback = upload
        .find("finishPostRefreshFeedback(refreshCompleted, {")
        .expect("cloud upload completion settles feedback against the refresh result");
    assert!(
        refresh < feedback
            && upload.contains("error: result?.record?.error || \"\",")
            && upload.contains("notice: uploadStatus === \"uploaded_processing\""),
        "upload errors must be delivered only after the authoritative refresh settles"
    );

    assert!(
        upload.contains(
            "const shareUrl = uploadFinished ? cloudShareUrl(result?.record) : \"\";"
        ) && upload.contains("await invoke(\"copy_text_to_clipboard\", { text: shareUrl });")
            && upload.contains("completionParts.push(\"link copied\");"),
        "completed public and unlisted uploads should copy their canonical share URL through the native clipboard"
    );
    assert!(
        native_library.contains("pub async fn copy_text_to_clipboard(")
            && app.contains("crate::library::copy_text_to_clipboard,"),
        "background upload completion needs a registered native text-clipboard command"
    );
    let redirect = upload
        .find("if (handoffDeletedReview) {")
        .expect("the uploaded Review clip redirects to the Cloud Library");
    let cloud_reload = upload
        .rfind("loadCloudClips({ force: true });")
        .expect("upload completion reloads the Cloud Library");
    assert!(
        upload.contains("PlayerCore.sameClipPath(currentClip.path, clip.path)")
            && upload[redirect..cloud_reload]
                .contains("if (currentClip && PlayerCore.sameClipPath(currentClip.path, clip.path)) closeReview();")
            && upload[redirect..cloud_reload].contains("gallerySource = \"cloud\";")
            && upload[redirect..cloud_reload].contains("exitSelectMode();"),
        "only the uploaded Review clip should close and hand off to Cloud after confirmed deletion"
    );
}

#[test]
fn local_library_cards_show_cloud_upload_activity() {
    let library = library_js();
    let css = styles_css();
    let card = js_function_body(&library, "clipCard");

    assert!(
        card.contains("const uploadBusy = CloudCore.uploadBusy(cloudRecord)")
            && card.contains("spinner.className = \"clip-upload-spinner\";")
            && card.contains("spinner.title = CloudCore.processing(cloudRecord) ? \"Uploaded — processing\" : \"Uploading clip\";")
            && css.contains(".clip-upload-spinner")
            && css.contains("@keyframes clip-upload-spin"),
        "busy local cloud uploads should render a labelled spinner beside the clip title"
    );
    assert!(
        card.find("nameRow.appendChild(name);") < card.find("nameRow.appendChild(spinner);"),
        "the upload spinner should follow the complete clip title"
    );
}

#[test]
fn post_upload_feedback_waits_for_a_completed_foreground_refresh() {
    let app_core = read_ui_js("app-core.js");
    let refresh = js_function_body(&app_core, "refresh");
    let finish = js_function_body(&app_core, "finishPostRefreshFeedback");
    let flush = js_function_body(&app_core, "flushDeferredPostRefreshFeedback");

    assert!(
        app_core.contains("var pendingPostRefreshFeedback = null;"),
        "background upload feedback needs one bounded pending slot"
    );
    for required in [
        "if (refreshCompleted)",
        "showPostRefreshFeedback(feedback);",
        "pendingPostRefreshFeedback = {",
        "error: error || pending.error || \"\",",
        "notice: notice || pending.notice || \"\",",
    ] {
        assert!(
            finish.contains(required),
            "post-refresh feedback settlement must include `{required}`"
        );
    }
    assert!(
        refresh.contains("if (completed) flushDeferredPostRefreshFeedback();"),
        "a completed foreground refresh must publish feedback queued while backgrounded"
    );
    assert!(
        flush.contains("pendingPostRefreshFeedback = null;")
            && flush.contains("showPostRefreshFeedback(feedback);"),
        "deferred feedback must be consumed exactly once"
    );
}

#[test]
fn keyboard_shortcuts_document_j_l_frame_step_and_arrows_seek() {
    let html = index_html();

    assert!(
        html.contains("<div><dt><kbd>J</kbd> <kbd>L</kbd></dt><dd>Step 10 frames</dd></div>"),
        "shortcut help must document J/L as the frame-step controls"
    );
    assert!(
        html.contains("<div><dt><kbd>&larr;</kbd> <kbd>&rarr;</kbd></dt><dd>Back / forward 5 seconds</dd></div>"),
        "shortcut help must document arrow keys as the coarse seek controls"
    );
    assert!(
        html.contains("<div><dt><kbd>&#8679;</kbd>+<kbd>&larr;</kbd>/<kbd>&rarr;</kbd></dt><dd>Nudge 1 second</dd></div>")
            && html.matches("Nudge 1 second").count() == 1,
        "the Shift+arrow nudge is documented once, in its own row"
    );
}

#[test]
fn settings_opens_as_popup_and_guards_unsaved_discard() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    for required in [
        "id=\"settings-page\" class=\"settings-page\" hidden role=\"dialog\" aria-modal=\"true\"",
        "id=\"settings-title\"",
        "id=\"settings-popup-shell\"",
        "id=\"settings-discard-warning\"",
        "Careful — your changes aren't saved.",
    ] {
        assert!(
            html.contains(required),
            "settings popup markup must include `{required}`"
        );
    }

    assert!(
        html.contains(
            "<button id=\"settings-close\" type=\"button\">Close</button>\n          <span id=\"settings-discard-warning\""
        ),
        "settings discard warning must render next to the footer close/discard button"
    );

    for required in [
        ".settings-popup-shell",
        ".settings-discard-warning",
        ".settings-save-glow",
        ".settings-shake",
        "@keyframes settings-shake",
        "@keyframes settings-save-glow",
    ] {
        assert!(
            css.contains(required),
            "settings popup CSS must include `{required}`"
        );
    }

    let popup_shell_rule = css_rule_body(&css, ".settings-popup-shell");
    assert!(
        css_decl_value(popup_shell_rule, "border-radius").is_some()
            && css_decl_value(popup_shell_rule, "overflow") == Some("hidden"),
        "settings popup shell must clip child backgrounds to preserve all rounded corners"
    );

    for required in [
        "function stableSettingsSnapshot(value)",
        "function settingsHaveUnsavedChanges()",
        "function syncSettingsDirtyState",
        "function showSettingsDiscardWarning()",
        "function resetSettingsDiscardWarning()",
        "function requestSettingsClose({ allowDiscard = true } = {})",
        "if (!settingsDiscardWarningArmed || !allowDiscard)",
        "$(\"settings-close\").textContent = dirty ? \"Discard Changes\" : \"Close\"",
        "$(\"settings-save\").classList.toggle(\"settings-save-glow\"",
        "showSettingsWarning(\"Careful — your changes aren't saved.\", { discard: true })",
        "$(\"rail-settings\").addEventListener(\"click\", () => {",
        "$(\"settings-close\").addEventListener(\"click\", requestSettingsClose)",
        "$(\"settings-page\").addEventListener(\"pointerdown\", (ev) => {",
        "if (ev.target === $(\"settings-page\")) requestSettingsClose({ allowDiscard: false });",
        "requestSettingsClose();",
    ] {
        assert!(
            js.contains(required),
            "settings popup JS must include `{required}`"
        );
    }

    assert!(
        js.contains("$(\"review-viewer\").hidden = !currentClip")
            && js.contains("$(\"gallery-view\").hidden = !!currentClip"),
        "settings popup must not hide the underlying review/gallery view"
    );
}

#[test]
fn settings_marks_changed_rows_and_tabs() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    for required in [
        "data-settings-key=\"open_on_startup\"",
        "data-settings-key=\"capture_mode capture_display_id capture_region window_title\"",
        "data-settings-key=\"audio.output_enabled audio.playback_sources\"",
        "data-settings-key=\"games.plugins\"",
        "data-settings-key=\"games.custom_games\"",
        "data-settings-key=\"cloud.default_visibility\"",
        "data-settings-key=\"hotkey hotkey_secondary\"",
    ] {
        assert!(
            html.contains(required),
            "settings dirty indicator markup must include `{required}`"
        );
    }

    for required in [
        ".setting-changed",
        ".settings-tabs .tab.settings-tab-changed::after",
    ] {
        assert!(
            css.contains(required),
            "settings dirty indicator CSS must include `{required}`"
        );
    }

    for required in [
        "var settingsIndicatorBaseline = null;",
        "function settingsValueAtPath(source, path)",
        "function settingKeyChanged(path, draft, baseline)",
        "function syncSettingsChangeIndicators()",
        "node.classList.toggle(\"setting-changed\", changed)",
        "tab.classList.toggle(\"settings-tab-changed\", changed)",
        "settingsIndicatorBaseline = readSettings();",
        "row.dataset.settingsKey = `games.plugins.${plugin.id}`;",
        "row.dataset.settingsKey = `games.custom_games.${game.id}`;",
    ] {
        assert!(
            js.contains(required),
            "settings dirty indicator JS must include `{required}`"
        );
    }
}

#[test]
fn settings_popup_review_feedback_edges_are_guarded() {
    let js = main_js();

    for required in [
        "function settingsBaselineForComparison()",
        "function stripEphemeralSettingsState(value)",
        "delete cloud.uploads;",
        "function resetSettingsBaselineFromForm()",
        "function flushSettingsDraftSync()",
        "function syncSettingsDraftFromForm({ resetDiscard = true } = {})",
        "syncSettingsDraftFromForm({ resetDiscard: false });",
        "function syncSettingsModalBackground()",
        "document.querySelector(\".sidebar\")",
        "node.inert = settingsOpen;",
        "node.setAttribute(\"aria-hidden\", settingsOpen ? \"true\" : \"false\")",
        "$(\"settings-page\").addEventListener(\"pointerdown\", (ev) => {",
        "if (ev.target === $(\"settings-page\")) requestSettingsClose({ allowDiscard: false });",
        "if (settingsOpen) {",
        "showSettingsDiscardWarning();",
        "return;",
        "flushSettingsDraftSync();",
        "row.dataset.settingsKey = `games.custom_games.${game.id}`;",
    ] {
        assert!(
            js.contains(required),
            "settings popup review feedback JS must include `{required}`"
        );
    }

    assert!(
        !js.contains("$(\"settings-page\").addEventListener(\"click\", (ev) => {\n  if (ev.target === $(\"settings-page\")) requestSettingsClose({ allowDiscard: false });\n});"),
        "settings backdrop close guard must not use click because drag release can dispatch click on the overlay"
    );
}

#[test]
fn osu_play_blocks_are_centered_and_taller_in_timeline() {
    let css = styles_css();
    let timeline_rule = css_rule_body(&css, ".timeline-main");
    let layer_rule = css_rule_body(&css, ".play-block-layer");
    let block_rule = css_rule_body(&css, ".play-block {");
    let incomplete_rule = css_rule_body(&css, ".play-block.incomplete");
    let active_rule = css_rule_body(&css, ".play-block.active,");

    assert_eq!(
        css_decl_value(timeline_rule, "height"),
        Some("56px"),
        "timeline band height anchors the centered osu! play block placement"
    );
    assert_eq!(
        css_decl_value(layer_rule, "top"),
        Some("18px"),
        "osu! play blocks should sit vertically centered in the timeline band"
    );
    assert_eq!(
        css_decl_value(layer_rule, "height"),
        Some("20px"),
        "osu! play block hit area should stay taller than the old compact rail"
    );
    assert_eq!(
        css_decl_value(block_rule, "height"),
        Some("20px"),
        "osu! play block visuals should fill the taller hit area"
    );
    assert!(
        main_js().contains("+ (play.incomplete ? \" incomplete\" : \"\")")
            && css_decl_value(incomplete_rule, "border-color").is_some()
            && css_decl_value(incomplete_rule, "background").is_some(),
        "incomplete osu! play blocks should receive their own purple timeline styling"
    );
    assert_eq!(
        css_decl_value(active_rule, "z-index"),
        Some("8"),
        "active osu! play blocks should paint above overlapping neighbors"
    );
}

#[test]
fn osu_play_rail_click_holds_selected_play_during_seek() {
    let js = main_js();

    assert!(
        js.contains("var selectedGamePlayIndex = -1")
            && js.contains("var selectedGamePlayPending = false")
            && js.contains("function selectGamePlay(index, playStart, playEnd)")
            && js.contains("selectedGamePlayPending = true;")
            && js.contains("if (options.keepGamePlaySelection || selectedGamePlayPending)")
            && js.contains("if (inSelectedPlay) selectedGamePlayPending = false;")
            && js.contains("selectGamePlay(index, play.start, play.end);")
            && js.contains("seekTo(play.start, { keepGamePlaySelection: true });")
            && js.contains("if (!options.keepGamePlaySelection) clearGamePlaySelection();")
            && js.contains("syncGamePlayRail(current, { keepGamePlaySelection: options.keepGamePlaySelection });")
            && js.contains("playActiveIndex(normalizedReviewPlays(), currentTime, selectedIndex, true)"),
        "Set plays clicks should highlight the clicked play immediately instead of waiting for the video seek to settle"
    );
}

#[test]
fn osu_account_settings_use_direct_api_credentials_and_guide() {
    let js = main_js();
    let app = app_rs();

    assert!(
        js.contains("invoke(\"save_osu_api_settings\"")
            && js.contains("invoke(\"test_osu_api_connection\"")
            && js.contains("invoke(\"open_osu_api_setup_guide\"")
            && app.contains("crate::osu_api::save_osu_api_settings")
            && app.contains("crate::osu_api::test_osu_api_connection")
            && app.contains("crate::osu_api::open_osu_api_setup_guide"),
        "osu! account settings must call direct osu! API commands instead of Cloud proxy commands"
    );
    let game_plugins_rs = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/game_plugins.rs"),
    )
    .expect("read src/game_plugins.rs");
    assert!(
        game_plugins_rs.contains("Client ID")
            && game_plugins_rs.contains("Client Secret")
            && game_plugins_rs.contains("osu! User ID or Username")
            && game_plugins_rs.contains("Test osu! API connection")
            && game_plugins_rs.contains("Open osu! API setup guide")
            && js.contains("setAttribute(\"aria-label\", control.aria_label)"),
        "osu! account settings should collect direct API credentials and expose a setup guide button via declarative manifest controls"
    );
    assert!(
        !js.contains("Connect Clipline Cloud to enable osu! login.")
            && !js.contains("Login with osu!")
            && !js.contains("cloud_osu_login")
            && !js.contains("cloud_osu_connection")
            && !app.contains("crate::cloud::cloud_osu_login")
            && !app.contains("crate::cloud::cloud_osu_connection"),
        "the old Cloud osu! login path should not stay user-visible once direct API credentials are used"
    );
}

#[test]
fn osu_play_rail_uses_thumbnail_metadata_rows() {
    let js = main_js();
    let core = player_core_js();
    let html = index_html();
    let css = styles_css();

    for required in [
        "game-play-thumb",
        "game-play-body",
        "game-play-song",
        "game-play-difficulty",
        "game-play-mods",
        "game-play-stars",
    ] {
        assert!(
            js.contains(required) && css.contains(required),
            "osu! play rail must render and style `{required}`"
        );
    }

    assert!(
        core.contains("coverUrl")
            && core.contains("starRating")
            && core.contains("\"CL\"")
            && core.contains("\"NOMOD\"")
            && core.contains("Incomplete")
            && core.contains("playExportRange")
            && !core.contains("\"estimated start\""),
        "osu! play rail formatting should expose thumbnails/stars, hide CL/nomod, mark incomplete plays, and avoid estimated-start copy"
    );
    assert!(
        html.contains("id=\"clip-menu-export-play\"")
            && js.contains("function showGamePlayContextMenu")
            && js.contains("function exportPlayClip")
            && js.contains("gamePlayContextTarget")
            && js.contains("clip-menu-export-play")
            && js.contains("includeMarkers: false")
            && js.contains("title: target.title"),
        "Set plays rows must use the app-owned context menu to export a play as a clean titled clip"
    );
}

#[test]
fn library_refresh_starts_osu_enrichment_retry() {
    let library = library_rs();

    assert!(
        library.contains("pub async fn list_clips(")
            && library.contains("app: AppHandle")
            && library.contains(
                "crate::osu_api::retry_pending_enrichment(&enrichment_app, retry_root).await",
            ),
        "list_clips should kick off the async osu! retry path during library refresh"
    );
}

#[test]
fn library_refresh_canonicalizes_the_media_root_once_before_scoping_clips() {
    let library = library_rs();
    let list_start = library
        .find("pub async fn list_clips(")
        .expect("list_clips command");
    let list_end = library[list_start..]
        .find("\npub(crate) fn list_clips_from_dir")
        .map(|offset| list_start + offset)
        .expect("list_clips helper follows command");
    let list = &library[list_start..list_end];

    assert!(list.contains("let canonical_scope_root = canonical_media_root(&scope_root)?;"));
    assert!(list.contains("allow_listed_clip_asset(&app, &canonical_scope_root,"));
    assert_eq!(
        list.matches("canonical_media_root(&scope_root)").count(),
        1,
        "the unchanging media root should be resolved once per Library refresh"
    );
}

#[test]
fn game_event_rail_does_not_run_on_every_animation_frame() {
    let js = main_js();
    let schedule_overlay = js_function_body(&js, "scheduleOverlayIdleCheck");

    assert!(
        !js.contains("function animatePlayhead")
            && !js.contains("requestAnimationFrame(animatePlayhead)")
            && !js.contains("cancelAnimationFrame(rafId)")
            && !js.contains("let rafId"),
        "playback should not keep vestigial requestAnimationFrame bookkeeping after rail sync moved to media events"
    );
    assert!(
        js.contains("gameEventRows = []")
            && js.contains("gameEventRows.push(button)")
            && !js.contains("document.querySelectorAll(\"[data-game-event-index]\")"),
        "event rail active-state updates should use cached row elements instead of querying the DOM each tick"
    );
    assert!(
        js.contains("video.addEventListener(\"timeupdate\"")
            && js.contains("const current = reviewPlayheadTime();")
            && js.contains("syncGameEventRail(current);"),
        "timeupdate should keep the event rail following playback without tying it to requestAnimationFrame"
    );
    assert!(
        schedule_overlay.contains("clearOverlayIdleCheck();")
            && schedule_overlay.contains("updateOverlay();")
            && schedule_overlay.contains("setTimeout")
            && schedule_overlay.contains("overlayTimerId = 0;")
            && schedule_overlay.contains("OVERLAY_HIDE_MS"),
        "overlay idle fade should use a one-shot timer instead of a playback-frame polling loop"
    );
}

#[test]
fn timeline_frames_only_paint_the_playhead_and_follow_playback() {
    let timeline = read_ui_js("review-timeline.js");
    let main = read_ui_js("main.js");
    let review = read_ui_js("review-player.js");
    let css = styles_css();
    let start = js_function_body(&timeline, "startPlayheadLoop");
    let stop = js_function_body(&timeline, "stopPlayheadLoop");
    assert!(start.contains("requestAnimationFrame") && stop.contains("cancelAnimationFrame"));
    let paint = js_function_body(&timeline, "paintPlayhead");
    assert!(paint.contains(".style.transform") && paint.contains("translate3d("));
    assert!(paint.contains("readout.textContent !=="));
    for body in [start, paint] {
        for forbidden in ["getBoundingClientRect", ".style.left", ".style.width", ".style.display", "paintTimeline(", "syncGame", "stopAtTrimEnd"] {
            assert!(!body.contains(forbidden), "{forbidden} on a playback frame");
        }
    }
    assert!(start.contains("reviewPlayheadTime()") && start.contains("maybeFollow("));
    assert!(main.contains("video.addEventListener(\"play\", () => {\n  startPlayheadLoop();"));
    for event in ["ended", "emptied"] {
        assert!(main.contains(&format!("video.addEventListener(\"{event}\", stopPlayheadLoop);")));
    }
    assert!(main.contains("video.addEventListener(\"pause\", () => {\n  stopPlayheadLoop();"));
    assert!(main.contains("document.addEventListener(\"visibilitychange\", () => {\n  if (document.hidden) {\n    stopPlayheadLoop();"));
    for name in ["closeReview", "suspendReviewPlayback"] {
        assert!(js_function_body(&review, name).contains("stopPlayheadLoop();"));
    }
    let trim = js_function_body(&timeline, "paintTrim");
    assert!(trim.contains("!simpleTrimMode") && trim.contains(".style.transform"));
    for forbidden in [".style.left", ".style.width", ".style.display"] {
        assert!(!trim.contains(forbidden));
    }
    assert_eq!(css_decl_value(css_rule_body(&css, "#playhead"), "will-change"), Some("transform"));
    for selector in ["#timeline", ".timeline-main"] {
        assert_eq!(css_decl_value(css_rule_body(&css, selector), "contain"), Some("layout style paint"));
    }
}

#[test]
fn timeline_batches_input_and_builds_layers_off_dom() {
    let timeline = read_ui_js("review-timeline.js");
    let main = read_ui_js("main.js");
    let review = read_ui_js("review-player.js");
    assert_eq!(main.matches(".addEventListener(\"wheel\", onTimelineWheel").count(), 1);
    assert!(!main.contains("$(\"ruler\").addEventListener(\"wheel\""));
    assert!(timeline.contains("typeof ResizeObserver === \"function\""));
    for name in ["moveDrag", "updateDrag", "panDragFrame"] {
        assert!(!js_function_body(&timeline, name).contains("getBoundingClientRect"));
    }
    for name in ["renderRuler", "renderPlayBlocks", "renderMarkers"] {
        let body = js_function_body(&timeline, name);
        assert!(body.contains("createDocumentFragment()") && body.contains("replaceChildren("));
        assert!(!body.contains("addEventListener("));
    }
    assert!(js_function_body(&timeline, "renderMarkers")
        .contains("if (markers !== renderedMarkerPanel) renderTimelineMarkerPanel(data);"));
    let bindings = js_function_body(&timeline, "bindTimelineButtons");
    assert!(bindings.contains("pointerover") && bindings.contains("layer.onclick"));
    let plays = js_function_body(&timeline, "renderPlayBlocks");
    assert!(plays.contains("activeGamePlayIndex"));
    assert!(plays.contains("timeline.appendChild(layer)"), "play blocks share the trim handles' stacking context");
    let open = js_function_body(&review, "openClip");
    assert!(open.contains("setTrim(0,") && open.contains("{ paint: false }"));
    assert_eq!(open.matches("applyView(").count(), 1);
    let metadata = main.split("video.addEventListener(\"loadedmetadata\",").nth(1).unwrap()
        .split("$(\"play-toggle\")").next().unwrap();
    assert!(metadata.contains("reconcileTimelineToMediaDuration();"), "metadata reconciles the timeline instead of resetting Trim");
    let reconcile = js_function_body(&timeline, "reconcileTimelineToMediaDuration");
    assert!(
        reconcile.contains("PlayerCore.metadataDurationPlan(") && reconcile.contains("viewDuration: timelineViewDuration"),
        "matching duration metadata reuses the initial timeline build, and Trim keeps its range"
    );
    let rails = read_ui_js("library-rails.js");
    for name in ["syncGameEventRail", "syncGamePlayRail"] {
        let sync = js_function_body(&rails, name);
        assert!(!sync.contains(".forEach(") && !sync.contains("querySelectorAll("));
        assert!(sync.contains("if (!dragging) row?.scrollIntoView"));
    }
    let css = styles_css();
    for selector in [".marker .glyph.img", ".game-event-rail .game-event-kind-icon img"] {
        assert_eq!(css_rule_body(&css, selector).matches("drop-shadow(").count(), 1);
    }
}

#[test]
fn player_shortcuts_use_the_logical_playhead_and_respect_group_controls() {
    let main = read_ui_js("main.js");
    assert!(main.contains("if (ev.ctrlKey || ev.altKey || ev.metaKey) return;\n  const intent = keyIntent("));
    for edge in ["set-in", "set-out"] {
        let intent = main.split(&format!("case \"{edge}\":")).nth(1).unwrap();
        assert!(intent.starts_with("\n      if (activeGroup()) break;"));
        assert!(intent.split("break;").nth(1).unwrap().contains("reviewPlayheadTime()"));
    }
    let rails = read_ui_js("library-rails.js");
    let reorder = rails.split("if (!event.altKey || ![\"ArrowUp\", \"ArrowDown\"].includes(event.key)) return;").nth(1).unwrap();
    assert!(reorder.starts_with("\n      event.stopPropagation();"));
    let timeline = read_ui_js("review-timeline.js");
    for name in ["jumpMarker", "zoomAtPlayhead", "setSimpleTrimMode", "startDrag"] {
        assert!(js_function_body(&timeline, name).contains("reviewPlayheadTime()"));
    }
    let play = js_function_body(&timeline, "togglePlay");
    assert!(play.contains("reviewPlayheadTime() >= trimEnd - 0.05"));
    assert!(play.find("seekTo(trimStart").unwrap() < play.find("video.play()").unwrap());
}

#[test]
fn trim_mode_playback_stops_at_the_out_point() {
    let js = main_js();
    let stop = js_function_body(&js, "stopAtTrimEnd");
    let schedule = js_function_body(&js, "scheduleTrimBoundaryCheck");
    let pending = js_function_body(&js, "trimBoundarySeekPending");
    let clear = js_function_body(&js, "clearTrimBoundaryCheck");

    assert!(
        stop.contains(
                "trimPlaybackStopTime(simpleTrimMode, video.paused, current, trimEnd)",
            )
            && stop.contains("video.pause();")
            && stop.contains("seekTo(stopTime,"),
        "trim playback should pause and settle exactly on the trim out-point"
    );
    assert!(
        schedule.contains("video.requestVideoFrameCallback")
            && schedule.contains("stopAtTrimEnd(metadata.mediaTime)")
            && schedule.contains("trimBoundarySeekPending()")
            && pending.contains("video.seeking")
            && pending.contains("reviewSeekState.targetTime < trimEnd")
            && schedule.contains("scheduleTrimBoundaryCheck();")
            && clear.contains("video.cancelVideoFrameCallback(trimBoundaryFrameCallback);")
            && js.contains(
                "video.addEventListener(\"play\", () => {\n  startPlayheadLoop();\n  const current = reviewPlayheadTime();\n  scheduleTrimBoundaryCheck();",
            )
            && js.contains("video.addEventListener(\"pause\", () => {\n  stopPlayheadLoop();\n  clearTrimBoundaryCheck();"),
        "trim playback should check every presented video frame instead of relying on coarse timeupdate events"
    );
}

#[test]
fn rail_shows_save_hotkey() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    assert!(
        html.contains("id=\"rail-hotkey\""),
        "sidebar rail must expose the current save hotkey"
    );
    assert!(
        js.contains("function updateHotkeyLabels(")
            && js.contains("rail-hotkey")
            && js.contains("Save Replay ("),
        "main.js must keep rail and button hotkey labels in sync"
    );
    assert!(
        css.contains(".rail-hotkey"),
        "rail hotkey needs stable compact styling"
    );
}

#[test]
fn recording_hotkey_and_rail_control_a_real_full_session() {
    let html = index_html();
    let js = main_js();
    let app = app_rs();
    let service = service_rs();

    for required in [
        "id=\"set-recording-hotkey\"",
        "id=\"set-recording-hotkey-2\"",
        "id=\"recording-hotkey-status\"",
        "aria-describedby=\"recording-hotkey-status\"",
        "Start / Stop recording",
        "id=\"rail-game\"",
    ] {
        assert!(
            html.contains(required),
            "recording controls need `{required}`"
        );
    }
    for required in [
        "const recordingKeybinds = [\"set-recording-hotkey\", \"set-recording-hotkey-2\"]",
        "recording_hotkey: recordingKeybinds[0] || null",
        "recording_hotkey_secondary: recordingKeybinds[1] || null",
        "$(\"set-recording-hotkey\").value = s.recording_hotkey || \"\"",
        "$(\"set-recording-hotkey-2\").value = s.recording_hotkey_secondary || \"\"",
        "function hotkeyStatusId(fieldId)",
        "if (fieldId.startsWith(\"set-recording-hotkey\")) return \"recording-hotkey-status\";",
        "$(\"rail-status\").addEventListener(\"click\", toggleSessionRecording)",
        "$(\"rail-game\").addEventListener(\"click\", toggleRecording)",
        "invoke(\"set_session_recording\"",
        "fullSessionRecordingActive = Boolean(requested);",
        "fullSessionRecordingActive",
    ] {
        assert!(
            js.contains(required),
            "recording UI must include `{required}`"
        );
    }
    assert!(
        app.contains("fn set_session_recording(")
            && app.contains("toggle_session_recording_from_hotkey")
            && app.contains("HookAction::ToggleRecording"),
        "native shell must route UI and global hotkey recording actions through RuntimeState"
    );
    assert!(
        service.contains("StartFullSession")
            && service.contains("StopFullSession")
            && service.contains("begin_full_session_recording(")
            && service.contains("finish_full_session_recording("),
        "the recorder loop must attach and finalize the existing full-session sink"
    );
}

#[test]
fn a_waiting_update_surfaces_on_the_rail_above_settings() {
    let html = index_html();
    let js = main_js();
    let app = app_rs();

    // Placement is the requirement, not merely presence: the button belongs
    // directly above Settings in the rail.
    let update_at = html
        .find("<button id=\"rail-update\"")
        .expect("rail update button exists");
    let update_end = html[update_at..]
        .find("</button>")
        .map(|offset| update_at + offset)
        .expect("the update button closes");
    let next_button = html[update_end..]
        .find("<button")
        .map(|offset| update_end + offset)
        .expect("another rail button follows");
    assert!(
        html[next_button..].starts_with("<button id=\"rail-settings\""),
        "Settings must be the very next button after the update button"
    );

    // Hidden by default, or an up-to-date build advertises an update.
    let update_tag_end = html[update_at..]
        .find('>')
        .map(|end| update_at + end)
        .expect("the update button tag is closed");
    assert!(
        html[update_at..update_tag_end].contains("hidden"),
        "the update button must start hidden"
    );

    // The `hidden` attribute alone is not enough: `.sidebar-rail button` sets
    // `display: grid`, which outranks the user-agent `[hidden]` rule and leaves
    // the button permanently visible.
    assert!(
        styles_css().contains("#rail-update[hidden] {\n  display: none;\n}"),
        "the rail's display rule must be overridden for the hidden update button"
    );

    // One update modal, reused. A second dialog would fight the first over
    // `pendingUpdate` and the shared `update-dialog-*` ids.
    assert_eq!(
        html.matches("<dialog id=\"update-dialog\"").count(),
        1,
        "the rail button must reuse the existing update dialog"
    );

    assert!(
        js.contains("listen(\"update-available\"")
            && js.contains("announceUpdate(e.payload)")
            && js.contains("showUpdateDialog(pendingUpdate)"),
        "the rail button must be driven by the update event and open the shared dialog"
    );

    // The launch and manual checks still open the dialog — the user is present
    // for both. The background poll can land mid-game, so it only lights the
    // button, and the button outlives dismissing the dialog either way.
    assert!(
        js.contains("function announceUpdate(")
            && js.contains("button.hidden = false")
            && js.contains("announceUpdate(update);\n      showUpdateDialog(update);"),
        "the launch check must light the rail button and still open the dialog"
    );
    let listener = js
        .split("listen(\"update-available\"")
        .nth(1)
        .expect("the update-available listener exists");
    assert!(
        !listener[..listener.find(");").unwrap_or(0)].contains("showUpdateDialog"),
        "the background poll must not open a modal over a running game"
    );

    // Dismissing must not strand the button. The rail click reopens the dialog
    // from `pendingUpdate`, and the poller stops after its first find, so
    // clearing it on cancel leaves a visible button that does nothing.
    let cancel = js
        .split("$(\"update-cancel\").addEventListener")
        .nth(1)
        .expect("the update-cancel handler exists");
    assert!(
        !cancel[..cancel.find("});").unwrap_or(0)].contains("pendingUpdate = null"),
        "dismissing the update dialog must not clear the update the rail button reopens"
    );

    // A background update-available event replaces `pendingUpdate` (the rail
    // payload) without touching an open dialog; Install must target the
    // update the dialog is showing, captured when it opened.
    let install = js_function_body(&js, "installPendingUpdate");
    assert!(
        install.contains("updateDialogUpdate || pendingUpdate"),
        "install must re-check the channel of the update the dialog shows, not the shared rail payload"
    );

    // A webview-owned poll would stop the moment the window closed to tray,
    // while the recorder kept running.
    assert!(
        app.contains("fn spawn_update_poller")
            && app.contains("spawn_update_poller(app.clone())")
            && app.contains("app.emit(\"update-available\""),
        "the native shell must poll for updates and announce them"
    );
}

#[test]
fn bookmark_hotkey_drops_a_user_placed_timeline_marker() {
    let html = index_html();
    let js = main_js();
    let app = app_rs();
    let service = service_rs();

    for required in [
        "id=\"set-bookmark-hotkey\"",
        "id=\"set-bookmark-hotkey-2\"",
        "id=\"bookmark-hotkey-status\"",
        "aria-describedby=\"bookmark-hotkey-status\"",
        "data-settings-key=\"bookmark_hotkey bookmark_hotkey_secondary\"",
        "Drop bookmark",
    ] {
        assert!(
            html.contains(required),
            "bookmark keybind settings need `{required}`"
        );
    }
    for required in [
        "const bookmarkKeybinds = [\"set-bookmark-hotkey\", \"set-bookmark-hotkey-2\"]",
        "bookmark_hotkey: bookmarkKeybinds[0] || null",
        "bookmark_hotkey_secondary: bookmarkKeybinds[1] || null",
        "$(\"set-bookmark-hotkey\").value = s.bookmark_hotkey || \"\"",
        "$(\"set-bookmark-hotkey-2\").value = s.bookmark_hotkey_secondary || \"\"",
        "\"set-bookmark-hotkey\",",
        "if (fieldId.startsWith(\"set-bookmark-hotkey\")) return \"bookmark-hotkey-status\";",
        "listen(\"bookmark-added\"",
    ] {
        assert!(js.contains(required), "bookmark UI must include `{required}`");
    }
    assert!(
        app.contains("HookAction::Bookmark")
            && app.contains("fn request_bookmark")
            && app.contains("Cmd::Bookmark")
            && app.contains("play_bookmark_added"),
        "the native shell must route the bookmark hotkey to the recorder and confirm it audibly"
    );
    assert!(
        service.contains("Cmd::Bookmark { pressed_at }")
            && service.contains("push_bookmark(t_s)")
            && service.contains("Event::BookmarkAdded"),
        "the recorder loop must place the bookmark on its own timeline and report it"
    );
    // The review timeline must show bookmarks past the game-review filters, or
    // a clip with no detected game would silently hide them.
    assert!(
        js.contains("clip.markers.bookmarks") && js.contains("PlayerCore.withBookmarks("),
        "the review player must merge sidecar bookmarks into its timeline markers"
    );
    assert!(
        player_core_js().contains("Bookmark: \"bookmark\""),
        "bookmarks need their own marker category so no game filter can hide them"
    );
    assert!(
        styles_css().contains(".marker-bookmark"),
        "bookmark pins need their own category color"
    );
}

#[test]
fn hotkey_capture_pauses_live_actions_until_blur() {
    let js = main_js();
    let app = app_rs();

    for required in [
        "invoke(\"set_hotkey_capture_active\", { active })",
        "function syncHotkeyCapturePause(",
        "function flushHotkeyCapturePause(",
        "queueMicrotask(resolve)",
        "function isHotkeyRecorderFocus(",
        "if (!focusHotkeyRecorder(field)) return",
        "firstRunHotkeyCapturing = true",
        "firstRunHotkeyCapturing = false",
        "hotkeyCaptureShouldPause()",
    ] {
        assert!(
            js.contains(required),
            "hotkey capture must pause live actions; missing `{required}`"
        );
    }
    for required in [
        "fn set_hotkey_capture_active",
        "fn effective_global_hotkeys",
        "fn apply_hotkey_capture_active",
        "fn commit_hotkey_capture_pause",
        "resume_hotkeys_after_ui_gone",
        "set_hotkey_capture_active,",
    ] {
        assert!(
            app.contains(required),
            "native hotkey capture pause missing `{required}`"
        );
    }
}

#[test]
fn rail_shows_connected_cloud_identity() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    for required in [
        "<button id=\"rail-profile\"",
        "id=\"rail-profile-avatar\"",
        "id=\"rail-profile-name\"",
    ] {
        assert!(
            html.contains(required),
            "rail profile markup must include `{required}`"
        );
    }
    for required in [
        "function syncRailProfile",
        "function refreshRailProfileIdentity",
        "function loadRailProfileAvatar",
        "function openRailProfile",
        "invoke(\"cloud_user_profile\")",
        "invoke(\"cloud_user_avatar\")",
        "invoke(\"open_cloud_user_profile\")",
        "connected_display_name",
        "railProfileAvatarKey",
        "$(\"rail-profile-name\")",
    ] {
        assert!(
            js.contains(required),
            "main.js must wire cloud rail profile behavior through `{required}`"
        );
    }
    for required in [
        ".rail-profile",
        ".rail-profile[hidden]",
        ".rail-profile-avatar",
        ".rail-profile-name",
    ] {
        assert!(
            css.contains(required),
            "rail cloud identity needs stable compact styling for `{required}`"
        );
    }
    assert!(
        app_rs().contains("crate::cloud::cloud_user_avatar"),
        "native command registry must expose cloud_user_avatar for the rail profile"
    );
    assert!(
        app_rs().contains("crate::cloud::cloud_user_profile"),
        "native command registry must expose cloud_user_profile for display-name refresh"
    );
    assert!(
        app_rs().contains("crate::cloud::open_cloud_user_profile"),
        "native command registry must expose open_cloud_user_profile for the rail profile button"
    );
}

#[test]
fn opening_multitrack_clip_starts_direct_and_prepares_default_sidecars() {
    let app_core = read_ui_js("app-core.js");
    let reset_selection = js_function_body(&app_core, "resetSelectedAudioTracks");
    let review = review_js();
    let open_clip = js_function_body(&review, "openClip");

    assert!(reset_selection.contains("defaultAudioTrackIds(clip)"));
    assert!(!reset_selection.contains("directPlaybackAudioTrackIds"));
    assert!(open_clip.contains("resetSelectedAudioTracks(clip);"));
    assert!(open_clip.contains(
        "currentReviewAudioTrackIds = PlayerCore.directPlaybackAudioTrackIds(clipAudioTracks(clip));"
    ));
    assert!(open_clip.contains("assignReviewVideoSource(clip.path, { resumeTime: 0 })"));
    assert!(open_clip.contains("video.play().catch(() => syncPlayState());"));
    assert!(open_clip.contains("requestSelectedAudioPreview();"));
    assert!(
        open_clip.find("video.play().catch(() => syncPlayState());")
            < open_clip.find("requestSelectedAudioPreview();"),
        "direct playback should start before the selected sidecars are prepared"
    );
    assert!(!open_clip.contains("applySelectedAudioTracksToPlayback"));
    assert!(!main_js().contains("function applyDefaultAudioSelectionIfNeeded"));
}

#[test]
fn review_header_meta_shows_file_name_not_folder_path() {
    let review = review_js();
    let main = read_ui_js("main.js");

    let mut pmeta_assignments: Vec<String> = Vec::new();
    for source in [&review, &main] {
        for (index, segment) in source.split("$(\"pmeta\").textContent").enumerate() {
            if index == 0 {
                continue;
            }
            let end = segment.find(';').unwrap_or(segment.len());
            pmeta_assignments.push(segment[..end].to_string());
        }
    }
    assert!(
        !pmeta_assignments.is_empty(),
        "expected #pmeta assignments in the review header"
    );
    for assignment in &pmeta_assignments {
        assert!(
            assignment.contains("reviewClipMeta("),
            "#pmeta must render through reviewClipMeta(...) so streams don't leak folders:{assignment}"
        );
        assert!(
            !assignment.contains(".path}"),
            "#pmeta must never display the clip's full folder path:{assignment}"
        );
    }
}

#[test]
fn review_and_upload_audio_controls_render_exact_selected_ids() {
    let app_core = read_ui_js("app-core.js");
    let review_panel = js_function_body(&app_core, "renderAudioTrackPanel");
    let upload_panel = js_function_body(&app_core, "renderUploadAudioTracks");
    assert!(review_panel.contains("PlayerCore.reviewAudioTrackRowState"));
    assert!(review_panel.contains("PlayerCore.applyReviewAudioTrackToggle"));
    assert!(upload_panel.contains("PlayerCore.reviewAudioTrackRowState"));
    assert!(upload_panel.contains("PlayerCore.applyReviewAudioTrackToggle"));
}

#[test]
fn review_audio_selection_is_persisted_before_clip_outputs() {
    let core = read_ui_js("app-core.js");
    let review = read_ui_js("review-clips.js");
    let cloud = read_ui_js("cloud.js");
    let setup = app_rs();

    assert!(core.contains("selected_audio_track_ids"));
    assert!(core.contains("invoke(\"set_clip_audio_selection\""));
    assert!(core.contains("queueAudioSelectionSave(currentClip"));
    assert!(review.contains("await flushAudioSelectionSave(sourceClip.path)"));
    assert!(review.contains("await flushAudioSelectionSave(clip.path)"));
    assert!(cloud.contains("await flushAudioSelectionSave(clip.path)"));
    assert!(setup.contains("crate::library::set_clip_audio_selection"));
}

#[test]
fn review_drift_ticks_keep_a_pending_seek_gate_alive() {
    let main = read_ui_js("main.js");
    let timeupdate = main.split("video.addEventListener(\"timeupdate\",").nth(1).unwrap()
        .split("video.addEventListener(").next().unwrap();
    let no_instances = timeupdate.find("Object.keys(reviewAudioOutputState.instances).length === 0").unwrap();
    let no_request = timeupdate.find("!reviewAudioOutputState.request").unwrap();
    let no_seek = timeupdate.find("!reviewAudioOutputState.transport.videoSeeking").unwrap();
    let tick = timeupdate.find("dispatchReviewAudioOutput({ type: \"driftTick\" });").unwrap();
    assert!(no_instances < no_request && no_request < no_seek && no_seek < tick);
}

#[test]
fn review_clip_actions_protect_the_foreground_and_current_clip() {
    let actions = read_ui_js("review-clips.js");
    for name in ["exportRangeAsClip", "copyClipToClipboard"] {
        let action = js_function_body(&actions, name);
        let capture = action.find("captureForegroundWork()").unwrap();
        let dispatch = action.find("await invoke(").unwrap();
        assert!(capture < dispatch && action.contains("reviewAsyncWorkStillCurrent("));
    }
    let export = js_function_body(&actions, "exportRangeAsClip");
    assert!(export.contains("!PlayerCore.sameClipPath(clip.path, exportedClip.path)"));
    assert!(export.contains("forgetGroupCompilations("));
    let play = js_function_body(&actions, "exportPlayClip");
    assert!(play.contains("exportPlayInFlight") && play.contains("finally"));
    let favorite = js_function_body(&actions, "toggleClipFavorite");
    assert!(favorite.contains("GalleryWindowCore.clipPathKey(clip.path)"));
    assert!(favorite.contains("{ ...latestClip, favorite:"));
    assert!(js_function_body(&read_ui_js("library.js"), "replaceClipInCache")
        .contains("PlayerCore.sameClipPath(clip.path, oldPath)"));
    let deletion = js_function_body(&actions, "applyDeletion");
    assert!(deletion.contains("syncGroupReviewHeader();") && deletion.contains("preloadNextGroupMember();"));
}

#[test]
fn confirmation_dialogs_reject_overlap_and_dismiss_on_backdrop_click() {
    let actions = read_ui_js("review-clips.js");
    for name in ["confirmDeleteDialog", "confirmQuit"] {
        let confirm = js_function_body(&actions, name);
        assert!(confirm.contains("if (dlg.open) return Promise.resolve(false);"));
        assert!(confirm.contains("if (event.target === dlg) finish(false);"));
        assert!(confirm.contains("dlg.addEventListener(\"click\", onBackdrop);"));
        assert!(confirm.contains("dlg.removeEventListener(\"click\", onBackdrop);"));
    }
}

#[test]
fn review_audio_pruning_preserves_fallback_and_muted_selection() {
    let app_core = read_ui_js("app-core.js");
    let prune = js_function_body(&app_core, "pruneSelectedAudioTracks");
    assert!(prune.contains("PlayerCore.selectedReviewAudioTrackIds"));
    assert!(!prune.contains("defaultAudioTrackIds"));
}

#[test]
fn review_player_applies_logical_seek_only_for_current_metadata() {
    let review = review_js();
    let assign = js_function_body(&review, "assignReviewVideoSource");
    let clear_error_handler = js_function_body(&review, "clearReviewSourceErrorHandler");
    let release = js_function_body(&review, "releaseReviewVideoSource");
    assert!(assign.contains("PlayerCore.beginSourceAssignment("));
    assert!(assign.contains("PlayerCore.metadataSeekDecision("));
    assert!(assign.contains("assignment.sourceGeneration !== reviewSourceGeneration"));
    assert!(assign.contains("clearReviewSourceErrorHandler();"));
    assert!(
        assign.contains("reviewSourceErrorHandler = () => reportReviewSourceError(assignment);")
    );
    assert!(assign.contains("video.addEventListener(\"error\", reviewSourceErrorHandler);"));
    assert!(!assign.contains("video.addEventListener(\"error\", () => reportReviewSourceError(assignment), { once: true })"));
    assert!(clear_error_handler
        .contains("video.removeEventListener(\"error\", reviewSourceErrorHandler);"));
    assert!(release.contains("clearReviewSourceErrorHandler();"));

    let seek_to = js_function_body(&review, "seekTo");
    assert!(seek_to.contains("PlayerCore.requestLogicalSeek("));
    assert!(seek_to.contains("reviewSeekState.metadataGeneration === reviewSourceGeneration"));

    assert!(review.contains("PlayerCore.seekedDecision("));
    assert!(review.contains("function reportReviewSourceError(assignment)"));
    assert!(assign.contains("video.addEventListener(\"error\""));
    assert!(review.contains("function reviewPlayheadTime()"));
    let prohibited_legacy_identifier = ["pending", "Seek"].concat();
    let player_core = read_ui_js("player-core.js");
    let main = read_ui_js("main.js");
    let task_two_scope = [
        ("tests/player_core.rs", include_str!("player_core.rs")),
        ("tests/ui_contract.rs", include_str!("ui_contract.rs")),
        ("ui/player-core.js", player_core.as_str()),
        ("ui/review-player.js", review.as_str()),
        ("ui/main.js", main.as_str()),
    ];
    let legacy_identifier_files: Vec<_> = task_two_scope
        .iter()
        .filter_map(|(path, source)| {
            source
                .contains(&prohibited_legacy_identifier)
                .then_some(*path)
        })
        .collect();
    assert!(
        legacy_identifier_files.is_empty(),
        "Task 2 scope must not retain `{prohibited_legacy_identifier}`; found in {}",
        legacy_identifier_files.join(", "),
    );
    assert!(!review.contains("reviewSeekRevision"));
}

#[test]
fn audio_sidecar_preparation_consumes_validated_hits_once() {
    let library = library_rs();
    assert!(
        !library.contains("ordered_hits"),
        "validated cache hits must be retained in the ordered result instead of rebuilt"
    );
}

#[test]
fn explicit_audio_preview_uses_one_pure_coalescing_queue() {
    // Preparation is single-flight and coalescing inside the reducer (#110 Slice 3):
    // the executor runs the one `startPrepare` it is given, protecting the paths the
    // reducer computed at that moment.
    let review = review_js();
    let writer = read_ui_js("review-audio-output.js");
    let prepare = js_function_body(&writer, "startReviewAudioPrepare");
    assert_eq!(writer.matches("invoke(\"prepare_clip_audio_sidecars\"").count(), 1);
    assert!(prepare.contains("protectedPreviewPaths: command.protectedPaths"));
    assert!(prepare.contains("type: \"prepareFinished\""));
    assert!(prepare.contains("type: \"prepareFailed\""));
    assert!(prepare.contains("files: (sidecars || []).map("), "the result travels as `files`, not the samples' `sidecars`");
    assert!(!review.contains("invoke(\"prepare_clip_audio_sidecars\""), "only the executor prepares");
    assert!(!review.contains("invoke(\"preview_clip_audio_tracks\""));
    for legacy in ["audioPreviewQueue", "runAudioPreviewRequest", "audioPreviewSeq"] {
        assert!(!review.contains(legacy), "the legacy preview queue `{legacy}` is gone");
    }
    let core = player_core_js();
    assert!(core.contains("const startPrepareIfIdle = "));
    for legacy in ["queueAudioPreviewRequest", "finishAudioPreviewRequest", "emptyAudioPreviewQueue"] {
        assert!(!core.contains(legacy), "the legacy queue `{legacy}` is gone");
    }
}

#[test]
fn audio_sidecar_transport_prepares_and_releases_hidden_media() {
    let app_core = read_ui_js("app-core.js");
    let review = review_js();
    for state in [
        "var reviewAudioMuted = false;",
        "var reviewAudioVolume = 1;",
        "var reviewAudioDriftTimer = 0;",
    ] {
        assert!(app_core.contains(state), "missing sidecar transport state `{state}`");
    }
    // The reducer owns the mode, the active set and request currentness (#110 Slice 3).
    for legacy in ["var reviewAudioMode", "var activeReviewAudioSidecars", "var reviewAudioSidecarGeneration"] {
        assert!(!app_core.contains(legacy), "`{legacy}` duplicates reducer state");
    }

    // Elements are created (on the reducer's `create`) and disposed by the output
    // writer: muted with auto preload, every listener attached before `src`.
    let writer = read_ui_js("review-audio-output.js");
    let commands = js_function_body(&writer, "runReviewAudioOutputCommands");
    assert!(commands.contains("createReviewAudioElement(command.key, command.path);"));
    let create = js_function_body(&writer, "createReviewAudioElement");
    assert!(create.contains("new Audio()"));
    assert!(create.contains("element.preload = \"auto\";"));
    assert!(create.contains("element.muted = true;"));
    assert!(create.contains("src = convertFileSrc(path);"));
    let src = create.find("element.src = src;").expect("the element gets its source");
    for listener in ["\"canplay\"", "\"error\"", "type: \"instanceReady\"", "type: \"instanceFailed\""] {
        let at = create.find(listener).unwrap_or_else(|| panic!("createReviewAudioElement wires {listener}"));
        assert!(at < src, "{listener} is wired before `src`");
    }
    assert!(!create.contains("type: \"register\""), "the reducer registers prepared sidecars itself");

    let release = js_function_body(&writer, "disposeReviewAudioElement");
    assert!(release.contains("element.pause();"));
    assert!(release.contains("element.removeAttribute(\"src\");"));
    assert!(release.contains("element.load();"));
    let clear = js_function_body(&review, "clearReviewAudioSidecars");
    assert!(clear.contains("type: \"clearSidecars\""));
    assert!(clear.contains("clearReviewAudioDriftTimer();"));
}

#[test]
fn audio_sidecar_transport_follows_only_the_video_clock() {
    let review = review_js();
    let main = read_ui_js("main.js");
    // Every sidecar, prepared or active, follows the video only through the reducer:
    // the legacy syncs, with their forced seeks of audible elements, are gone.
    for legacy in ["function syncReviewAudioSidecars(", "function syncReviewAudioSidecarSet(", "audioSidecarSyncDecision"] {
        assert!(!review.contains(legacy), "legacy sync `{legacy}` is gone");
    }
    assert!(!main.contains("syncReviewAudioSidecars("));
    assert!(!player_core_js().contains("audioSidecarSyncDecision"));
    for (event, dispatch) in [
        ("play", "type: \"videoPlay\""),
        ("pause", "type: \"videoPause\""),
        ("timeupdate", "type: \"driftTick\""),
        ("ratechange", "type: \"videoRate\""),
    ] {
        let handler = main
            .split(&format!("video.addEventListener(\"{event}\""))
            .nth(1)
            .and_then(|tail| tail.split("video.addEventListener(").next())
            .unwrap_or_else(|| panic!("video {event} handler"));
        assert!(handler.contains(dispatch), "video {event} must dispatch `{dispatch}`");
    }
    assert!(review.contains("window.setInterval(() => dispatchReviewAudioOutput({ type: \"driftTick\" }), 500)"));

    // Play rejections and rollbacks go through the reducer (#110 Slice 2).
    let writer = read_ui_js("review-audio-output.js");
    let play = js_function_body(&writer, "playReviewAudioElement");
    assert!(play.contains("type: \"playRejected\""), "a rejected play() is a reducer event");
    assert!(play.contains("playId"), "the rejection carries its playId");
    assert!(!play.contains("AbortError"), "the reducer, not the executor, ignores AbortError");
    let sample = js_function_body(&writer, "sampleReviewVideo");
    for field in ["duration: video.duration", "trimEnd: simpleTrimMode ? trimEnd : null", "now: performance.now()"] {
        assert!(sample.contains(field), "the video sample carries `{field}`");
    }
    assert!(review.contains("onReviewAudioReport = (command) => {"));
    assert!(review.contains("else if (command.kind === \"rollback\") handleReviewAudioSidecarFailure(command);"));
    // Report handlers follow the reducer; a dispatch here could undo what the same
    // transition did (a rollback's clear destroying a set promoted after it).
    let failure = js_function_body(&review, "handleReviewAudioSidecarFailure");
    assert!(!failure.contains("dispatchReviewAudioOutput("), "the rollback handler must not dispatch");
    assert!(!failure.contains("clearReviewAudioSidecars("), "the rollback handler must not clear (that dispatches)");
}

#[test]
fn every_video_seek_goes_through_the_audio_seek_gate() {
    // `videoSeekStart` is dispatched before every executed video seek, and the gate
    // opens only for a seek that really completed.
    let review = review_js();
    let main = read_ui_js("main.js");
    let gate = js_function_body(&review, "seekReviewVideo");
    let start = gate.find("type: \"videoSeekStart\"").expect("gate dispatches videoSeekStart");
    let assign = gate.find("video.currentTime = time;").expect("gate assigns the seek");
    let immediate = gate.find("if (!video.seeking) {").expect("check for a seek that did not start");
    let reconciled = gate.find("reviewSeekState = PlayerCore.reconcileImmediateSeek(")
        .expect("clear the logical target before sampling the playhead");
    let done = gate.find("dispatchReviewAudioOutput({ type: \"videoSeeked\" });")
        .expect("a seek that did not start completes at once");
    assert!(start < assign && assign < immediate && immediate < reconciled && reconciled < done);

    // The only other assignment is the clip-start settlement to 0 (PR #109).
    let mut assignments = Vec::new();
    for entry in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")).expect("read ui/") {
        let path = entry.expect("ui entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("js") {
            continue;
        }
        let source = fs::read_to_string(&path).expect("read script");
        for line in source.lines() {
            let code = line.trim();
            if code.contains("video.currentTime =") && !code.contains("video.currentTime ==") {
                assignments.push(code.to_string());
            }
        }
    }
    assignments.sort();
    assert_eq!(
        assignments,
        vec![
            "video.currentTime = decision.applyTime;".to_string(),
            "video.currentTime = time;".to_string(),
        ],
        "every other video seek must go through seekReviewVideo"
    );
    let metadata = js_function_body(&review, "assignReviewVideoSource");
    assert!(metadata.contains("if (decision.applyTime > 0) seekReviewVideo(decision.applyTime);"));
    // The source change carries the clip and generation selections are checked against.
    assert!(metadata.contains("type: \"sourceChanged\",\n    clipPath: currentClip ? currentClip.path : null,\n    sourceGeneration: assignment.sourceGeneration,"));
    // A paused clip is woken once its metadata arrives (sidecars may have aligned first).
    let applied = metadata.find("video.currentTime = decision.applyTime;").expect("settlement");
    let reconciled = metadata.find("reviewSeekState = PlayerCore.reconcileImmediateSeek(").expect("reconcile immediate settlement");
    let woke = metadata.find("dispatchReviewAudioOutput({ type: \"videoMetadata\" });").expect("metadata wakes the reducer");
    assert!(applied < reconciled && reconciled < woke);
    // Releasing the source and a load error also reset the transport, so a seek in
    // flight cannot leave the gate set.
    assert!(js_function_body(&review, "releaseReviewVideoSource")
        .contains("dispatchReviewAudioOutput({ type: \"sourceChanged\", clipPath: null, sourceGeneration });"));
    assert!(js_function_body(&review, "reportReviewSourceError")
        .contains("dispatchReviewAudioOutput({ type: \"sourceChanged\", clipPath: null, sourceGeneration: null });"));
    // A load error disposes the sidecars first; dropping their claims in place would
    // unmute a sidecar that may still be seeking.
    let error = js_function_body(&review, "reportReviewSourceError");
    let clear = error.find("clearReviewAudioSidecars(\"direct\");").expect("a load error clears the sidecars");
    let reset = error.find("type: \"sourceChanged\"").expect("a load error resets the transport");
    assert!(clear < reset);

    let timeline = read_ui_js("review-timeline.js");
    assert!(js_function_body(&timeline, "seekTo").contains("seekReviewVideo(target);"));
    let seeked = timeline
        .split("video.addEventListener(\"seeked\"")
        .nth(1)
        .and_then(|tail| tail.split("function seekBy").next())
        .expect("seeked handler");
    assert!(seeked.contains("if (decision.applyTime != null) seekReviewVideo(decision.applyTime);"));
    assert!(seeked.contains("if (video.seeking) return;"));
    assert!(seeked.contains("else dispatchReviewAudioOutput({ type: \"videoSeeked\" });"));

    // Browser-initiated seeks enter the gate from the native event, once.
    let seeking = main
        .split("video.addEventListener(\"seeking\"")
        .nth(1)
        .and_then(|tail| tail.split("video.addEventListener(").next())
        .expect("seeking handler");
    assert!(seeking.contains("if (!reviewAudioOutputState.transport.videoSeeking)"));
    assert!(seeking.contains("type: \"videoSeekStart\""));
}

#[test]
fn audio_sidecar_transport_owns_logical_mute_volume_and_lifecycle() {
    let review = review_js();
    let main = read_ui_js("main.js");
    // Output is decided by the reducer from its own mode and the user's mute and
    // volume, and applied to the video and the sidecars by the single writer.
    let output = js_function_body(&review, "applyReviewAudioOutput");
    assert!(output.contains("type: \"setOutput\""));
    for field in ["userMuted: reviewAudioMuted", "volume: reviewAudioVolume"] {
        assert!(output.contains(field), "applyReviewAudioOutput must pass `{field}`");
    }
    assert!(!output.contains("mode:"), "the mode belongs to the reducer");
    let core = player_core_js();
    let map = core
        .split("const audioOutputMap = ")
        .nth(1)
        .and_then(|tail| tail.split("const audioOutputAuditEntry").next())
        .expect("audioOutputMap is defined");
    assert!(map.contains("reviewAudioOutputDecision("), "the output map uses the logical decision");
    let writer = read_ui_js("review-audio-output.js");
    let phase = js_function_body(&writer, "applyReviewAudioOutputPhase");
    assert!(phase.contains("apply(\"video\", video, map.video);"), "the writer applies the video's output");

    let sync_volume = js_function_body(&review, "syncVolume");
    assert!(sync_volume.contains("reviewAudioMuted"));
    assert!(sync_volume.contains("reviewAudioVolume"));
    let toggle_mute = js_function_body(&review, "toggleMute");
    assert!(toggle_mute.contains("reviewAudioMuted"));
    assert!(!toggle_mute.contains("video.muted"));
    assert!(main.contains("reviewAudioVolume = Number($(\"volume-slider\").value);"));
    assert!(main.contains("applyReviewAudioOutput();"));

    for lifecycle in [
        "assignReviewVideoSource",
        "releaseReviewVideoSource",
        "releaseVideoFileHandle",
        "suspendReviewPlayback",
        "openClip",
        "closeReview",
    ] {
        assert!(
            js_function_body(&review, lifecycle).contains("clearReviewAudioSidecars("),
            "{lifecycle} must clear sidecar file handles and callbacks"
        );
    }
}

#[test]
fn preview_failure_keeps_source_and_reverts_controls_to_audible_selection() {
    let review = review_js();
    let restore = js_function_body(&review, "restoreAudibleAudioSelection");
    assert!(restore.contains("selectedAudioTrackIds = new Set(currentReviewAudioTrackIds);"));
    assert!(restore.contains("renderAudioTrackPanel();"));
    assert!(restore.contains("queueAudioSelectionSave(currentClip, selectedAudioTrackIdsForClip());"));
    assert!(restore.contains("setDeckStatus(message, { transient });"));
    assert!(!restore.contains("setReviewVideoSource"));
}

#[test]
fn valid_sidecar_activation_reads_latest_player_state_without_swapping_video() {
    // A selection is a reducer request; the prepared set is aligned against the live
    // player state and promoted by the reducer (#110 Slice 3). The video source is
    // never touched by an audio selection.
    let review = review_js();
    let request = js_function_body(&review, "requestSelectedAudioPreview");
    assert!(request.contains("type: \"selectTracks\""));
    for field in ["clipPath: clip.path", "sourceGeneration: reviewSourceGeneration", "selectionKey", "kind"] {
        assert!(request.contains(field), "selectTracks carries `{field}`");
    }
    for forbidden in ["setReviewVideoSource", "assignReviewVideoSource", "video.src", "await "] {
        assert!(!request.contains(forbidden), "requestSelectedAudioPreview must not use `{forbidden}`");
    }
    for legacy in ["function activatePreparedReviewAudioSidecars(", "function prepareReviewAudioSidecars(", "type: \"promote\""] {
        assert!(!review.contains(legacy), "the async activation chain `{legacy}` is gone");
    }
    let core = player_core_js();
    assert!(core.contains("const tryPromoteRequest = "), "promotion happens in the reducer");
    let applied = js_function_body(&review, "handleReviewAudioSelectionApplied");
    assert!(applied.contains("currentReviewAudioTrackIds = [...report.trackIds];"));
    assert!(applied.contains("currentReviewAudioKey = report.selectionKey;"));
    assert!(applied.contains("refreshReviewAudioDriftTimer();"));
}

#[test]
fn audio_sidecar_activation_is_generation_gated_and_disposes_stale_sets() {
    // Currentness lives in the reducer: a selection or preparation result for
    // another clip or source generation is stale (properties pin the behavior).
    let review = review_js();
    assert!(!review.contains("previewRequestStillCurrent"));
    assert!(!review.contains("reviewAudioSidecarGeneration"));
    let core = player_core_js();
    assert!(core.contains("const requestIsCurrent = "));
    assert!(core.contains("event.clipPath !== state.source.clipPath"));
    assert!(core.contains("|| event.sourceGeneration !== state.source.generation"));
}

#[test]
fn direct_and_muted_audio_selections_clear_sidecars_without_changing_video_source() {
    let review = review_js();
    let request = js_function_body(&review, "requestSelectedAudioPreview");
    assert!(request.contains("const kind = selected.length === 0\n    ? \"muted\"\n    : PlayerCore.reviewSelectionNeedsPreview(tracks, selected) ? \"sidecars\" : \"direct\";"));
    assert!(!request.contains("setReviewVideoSource"));
    assert!(!request.contains("assignReviewVideoSource"));
    assert!(!request.contains("video.src"));
}

#[test]
fn returning_to_fallback_invalidates_an_inflight_audio_preview() {
    // Selecting direct or muted cancels the request in the reducer (its prepared
    // elements are disposed; an in-flight result arrives stale). Pinned by the
    // `supersededRequestDiscardsPending` property; here, only the wiring.
    let core = player_core_js();
    let select = core
        .split("if (type === \"selectTracks\") {")
        .nth(1)
        .and_then(|tail| tail.split("if (type === \"prepareFinished\"").next())
        .expect("selectTracks branch");
    let direct = select.find("if (event.kind === \"muted\" || event.kind === \"direct\") {").expect("fallback branch");
    assert!(select[direct..].contains("discardRequest(next, commands);"), "a fallback discards the request");
}

#[test]
fn timeline_and_media_events_render_the_logical_playhead() {
    let review = review_js();
    let main = read_ui_js("main.js");
    assert!(js_function_body(&review, "paintTimeline").contains("reviewPlayheadTime()"));
    assert!(js_function_body(&review, "seekBy").contains("reviewSeekState.targetTime"));
    assert!(main.contains("const current = reviewPlayheadTime();"));
}

#[test]
fn opening_a_clip_clears_only_the_previous_clips_seek_state() {
    let review = review_js();
    let open_clip = js_function_body(&review, "openClip");
    assert!(open_clip.contains("reviewSeekState = PlayerCore.createLogicalSeekState();"));
    assert!(open_clip.contains("assignReviewVideoSource(clip.path, { resumeTime: 0 })"));
}

#[test]
fn every_review_video_source_mutation_uses_generation_helpers() {
    let review = review_js();
    assert_eq!(
        review.matches("video.src = convertFileSrc(path);").count(),
        1
    );
    assert_eq!(review.matches("video.removeAttribute(\"src\");").count(), 1);
    assert_eq!(review.matches("video.load();").count(), 1);

    let restore_rename = js_function_body(&review, "restoreVideoAfterRename");
    assert!(restore_rename.contains("setReviewVideoSource(path, {"));
    let set_source = js_function_body(&review, "setReviewVideoSource");
    assert!(set_source
        .contains("assignReviewVideoSource(path, { resumeTime, onLoadedMetadata: restore })"));
    let open_clip = js_function_body(&review, "openClip");
    assert!(open_clip.contains("assignReviewVideoSource(clip.path, { resumeTime: 0 })"));

    for name in [
        "releaseVideoFileHandle",
        "suspendReviewPlayback",
        "closeReview",
    ] {
        assert!(
            js_function_body(&review, name).contains("releaseReviewVideoSource();"),
            "{name} must invalidate source ownership before releasing video.src"
        );
    }
}

#[test]
fn native_background_lifecycle_releases_heavy_frontend_state() {
    let app = app_rs();
    let js = main_js();
    let tray_start = app
        .find("fn send_main_window_to_tray")
        .expect("send-to-tray helper");
    let tray_end = app[tray_start..]
        .find("fn quit_app")
        .map(|offset| tray_start + offset)
        .expect("quit helper follows tray helper");
    let tray_helper = &app[tray_start..tray_end];
    let suspend_start = js
        .find("function suspendReviewPlayback(")
        .expect("frontend suspend helper");
    let close_review_start = js.find("function closeReview()").unwrap();
    let suspend_helper = &js[suspend_start..close_review_start];

    assert!(
        tray_helper.contains("WindowLifecycleMode::Destroying")
            && tray_helper.contains("window.destroy()")
            && tray_helper.contains("WINDOW_LIFECYCLE_EVENT"),
        "native close-to-tray must destroy the webview and publish Destroying"
    );
    assert!(
        !app.contains("fn hide_autostart_webviews"),
        "create:false makes hide_autostart_webviews obsolete"
    );
    assert!(
        js.contains("listen(\"window-lifecycle\"")
            && js.contains("applyWindowLifecycleSnapshot(event.payload)"),
        "frontend must consume revisioned native lifecycle snapshots"
    );
    let ready = js_function_body(&js, "reportFrontendReady");
    let listener_ready = ready
        .find("await windowLifecycleListenerReady")
        .expect("frontend_ready waits for lifecycle listener registration");
    let ready_invoke = ready
        .find("invoke(\"frontend_ready\")")
        .expect("frontend_ready invoke");
    assert!(
        listener_ready < ready_invoke,
        "the durable snapshot must be requested only after lifecycle events can be received"
    );
    assert!(
        suspend_helper.contains("clearReviewAudioSidecars(\"direct\");")
            && suspend_helper.contains("clearOverlayIdleCheck();")
            && suspend_helper.contains("video.pause();")
            && suspend_helper.contains("releaseReviewVideoSource();"),
        "suspending playback must cancel preview work, stop overlay timers, and unload the video"
    );
    assert!(
        suspend_helper.contains("currentClip = null;")
            && suspend_helper.contains("currentReviewMediaPath = null;")
            && suspend_helper.contains("updateViews();"),
        "suspending playback must also leave the editor state so reopening from tray cannot show a src-less current clip"
    );
    let release = js_function_body(&js, "releaseBackgroundUi");
    for required in [
        "localClipsRequestGate.invalidate();",
        "cloudClipsRequestGate.invalidate();",
        "releaseBackgroundSettingsUi();",
        "suspendReviewPlayback({ renderGallery: false });",
        "clearHeavyGalleryDom();",
    ] {
        assert!(
            release.contains(required),
            "background entry must release/invalidate `{required}`"
        );
    }
    assert!(
        !release.contains("renderClips()"),
        "background teardown must not immediately rebuild gallery DOM"
    );
}

#[test]
fn tray_left_click_opens_the_app_instead_of_the_menu() {
    let app = app_rs();

    // The tray menu must stay on right click: tauri's default is to also show
    // it on left click, which steals the click that should open the app.
    assert!(
        app.contains(".show_menu_on_left_click(false)")
            && app.contains("should_open_on_tray_click"),
        "left click must open the main window while the menu stays on right click"
    );
}

#[test]
fn lifecycle_guards_refreshes_posters_and_cloud_media_completions() {
    let app_core = read_ui_js("app-core.js");
    let library = library_js();
    let cloud = read_ui_js("cloud.js");
    let main = read_ui_js("main.js");
    let settings = settings_js();
    let review = review_js();

    assert!(
        app_core.contains("WindowLifecycleCore.requestRefresh(windowLifecycleState)")
            && main.contains("if (!requestWindowRefresh()) return;"),
        "background event bursts must coalesce into a single dirty refresh"
    );
    let refresh_clips = js_function_body(&library, "refreshClips");
    assert!(
        refresh_clips.contains("isForegroundWorkCurrent(lifecycleWork)")
            && refresh_clips.contains("localClipsRequestGate.isCurrent("),
        "local library responses must satisfy both lifecycle and request generations"
    );
    let poster = js_function_body(&library, "loadCardPoster");
    assert!(
        poster.contains("captureForegroundWork()")
            && poster.contains("isForegroundWorkCurrent(lifecycleWork)"),
        "poster completions from an old foreground generation must be ignored"
    );
    let cloud_open = js_function_body(&cloud, "openCloudEntryInApp");
    let stale_guard = cloud_open
        .find("if (!isForegroundWorkCurrent(lifecycleWork)) return;")
        .expect("cloud download stale-generation guard");
    let open_clip = cloud_open
        .find("openClip({")
        .expect("cloud download opens a clip");
    assert!(
        stale_guard < open_clip,
        "a cloud download completing after background entry must not recreate media"
    );
    assert!(
        main.contains("transition.missedBackground") && main.contains("releaseBackgroundUi();"),
        "a revision gap returning to foreground must reconcile missed teardown"
    );
    let mic_test = js_function_body(&settings, "testMic");
    assert!(
        mic_test.contains("captureForegroundWork()")
            && mic_test.contains("isForegroundWorkCurrent(lifecycleWork)"),
        "microphone setup must not complete into an old foreground generation"
    );
    assert!(
        review.contains("function reviewAsyncWorkStillCurrent(")
            && review.contains("reviewSourceGeneration === expectedSourceGeneration"),
        "rename completion must require both lifecycle and review-source generations"
    );
    let initial_settings = js_function_body(&main, "loadInitialSettings");
    assert!(
        initial_settings.contains("isForegroundWorkCurrent(lifecycleWork)")
            && main.contains("foregroundBootPromise")
            && main.contains("foregroundBootCompleted"),
        "initial settings work must be generation guarded and retryable after failure"
    );
}

#[test]
fn initial_settings_tab_state_matches_visible_section() {
    let html = index_html();
    let tabs_start = html.find("id=\"settings-tabs\"").expect("settings tabs");
    let tabs_end = html[tabs_start..]
        .find("</nav>")
        .map(|offset| tabs_start + offset)
        .expect("settings tabs close");
    let tabs = &html[tabs_start..tabs_end];

    let mut active_tabs = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = tabs[cursor..].find("<button") {
        let start = cursor + offset;
        let end = tabs[start..]
            .find('>')
            .map(|tag_end| start + tag_end)
            .expect("tab button closes");
        let tag = &tabs[start..=end];
        if tag_attr(tag, "class")
            .is_some_and(|class| class.split_whitespace().any(|c| c == "active"))
        {
            active_tabs.push(tag_attr(tag, "data-tab").expect("active tab has data-tab"));
        }
        cursor = end + 1;
    }
    assert_eq!(
        active_tabs.len(),
        1,
        "settings must have exactly one active initial tab"
    );
    let active_tab = active_tabs[0];

    let mut visible_sections = Vec::new();
    cursor = 0;
    while let Some(offset) = html[cursor..].find("<div class=\"settings-section\"") {
        let start = cursor + offset;
        let end = html[start..]
            .find('>')
            .map(|tag_end| start + tag_end)
            .expect("settings section opens");
        let tag = &html[start..=end];
        let section = tag_attr(tag, "data-section").expect("settings section has data-section");
        let hidden = tag
            .split_whitespace()
            .any(|part| part == "hidden" || part == "hidden>");
        if hidden {
            assert_ne!(
                section, active_tab,
                "the initially active settings section must not be hidden"
            );
        } else {
            visible_sections.push(section);
        }
        cursor = end + 1;
    }
    assert_eq!(
        visible_sections,
        vec![active_tab],
        "only the active settings tab's section should be visible before first interaction"
    );
}

#[test]
fn settings_tabs_preserve_unsaved_draft_until_save() {
    let js = main_js();
    let tab_handler_start = js
        .find("document.querySelectorAll(\"#settings-tabs .tab\")")
        .expect("settings tab handler");
    let timeline_start = js[tab_handler_start..]
        .find("$(\"timeline\")")
        .map(|offset| tab_handler_start + offset)
        .expect("timeline handler follows settings tabs");
    let tab_handler = &js[tab_handler_start..timeline_start];
    let save_handler_start = js
        .find("$(\"settings-save\").addEventListener")
        .expect("settings save handler");
    let video_start = js[save_handler_start..]
        .find("video.addEventListener")
        .map(|offset| save_handler_start + offset)
        .expect("video handlers follow settings save");
    let save_handler = &js[save_handler_start..video_start];
    let sync_start = js
        .find("function syncSettingsDraftFromForm({ resetDiscard = true } = {})")
        .expect("settings draft sync helper");
    let fill_start = js[sync_start..]
        .find("function fillSettings")
        .map(|offset| sync_start + offset)
        .expect("fillSettings follows settings draft sync helper");
    let sync_helper = &js[sync_start..fill_start];

    assert!(
        js.contains("settingsDraft = null")
            && js.contains("function settingsFormSource()")
            && js.contains("function syncSettingsDraftFromForm({ resetDiscard = true } = {})"),
        "settings must keep an explicit unsaved draft while the settings page is open"
    );
    assert!(
        tab_handler.contains("syncSettingsDraftFromForm();"),
        "switching tabs must snapshot edits before the current section is hidden"
    );
    assert!(
        save_handler.contains("const settings = syncSettingsDraftFromForm();")
            && save_handler.contains("invoke(\"save_settings\", { settings })"),
        "Save Settings must submit the accumulated draft, not only the visible tab state"
    );
    assert!(
        sync_helper.contains("settingsDraft = readSettings();")
            && !sync_helper.contains("return settingsDraft || {};"),
        "Save Settings must fall back to a full form snapshot, not {{}}, when settings are not loaded yet"
    );
    assert!(
        js.contains("settings-page\").addEventListener(\"input\", (event) => {\n  if (!event.target.closest(\"#settings-panel-support\")) scheduleSettingsDraftSync();")
            && js.contains("settings-page\").addEventListener(\"change\", (event) => {\n  if (!event.target.closest(\"#settings-panel-support\")) syncSettingsDraftFromForm();"),
        "settings form edits must continuously refresh the draft before async tab renderers repaint controls"
    );
    assert!(
        js.contains("const audio = settingsFormSource().audio || defaultAudioSettings();")
            && js.contains("const selected = settingsFormSource().video_encoder || \"auto\";")
            && js.contains("function captureSettingsValue(settings = settingsFormSource())"),
        "async settings renderers must use the draft as their source while settings are being edited"
    );

    for renderer in [
        "function renderCaptureTargetSelect()",
        "function renderAudioDeviceSelects()",
        "function renderVideoEncoderSelect()",
    ] {
        let start = js.find(renderer).expect("settings option renderer");
        let end = js[start + renderer.len()..]
            .find("\nfunction ")
            .map(|offset| start + renderer.len() + offset)
            .expect("next function follows renderer");
        let body = &js[start..end];
        assert!(
            !body.contains("syncSettingsDraftFromForm()"),
            "settings option renderers must not re-read stale DOM state while fillSettings is repainting"
        );
    }
}

#[test]
fn player_metadata_is_in_the_header_and_marker_filters_are_recoverable() {
    let html = index_html();
    let header = html.find("<header class=\"review-head\">").unwrap();
    let header_end = header + html[header..].find("</header>").unwrap();
    let metadata = html.find("id=\"game-metadata-panel\"").unwrap();
    assert!(
        header < metadata && metadata < header_end,
        "game details belong beside the clip title in the header"
    );
    assert!(html[header..header_end].contains("class=\"review-heading\""));
    let css = styles_css();
    assert_eq!(
        css_decl_value(css_rule_body(&css, ".review-heading"), "flex-wrap"),
        Some("wrap")
    );
    assert_eq!(
        css_decl_value(css_rule_body(&css, ".review-viewer"), "grid-template-rows"),
        Some("auto minmax(0, 1fr) auto")
    );
    for id in [
        "timeline-marker-panel",
        "timeline-marker-list",
        "timeline-markers-visibility",
        "timeline-markers-bookmarks",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "player filter control: {id}"
        );
    }
    let timeline = read_ui_js("review-timeline.js");
    assert!(timeline.contains("editPoints(timelineMarkerData().timelineMarkers"));
    assert!(js_function_body(&timeline, "renderMarkers").contains("const data = timelineMarkerData();"));
    assert!(js_function_body(&timeline, "jumpMarker").contains("timelineMarkerData().timelineMarkers"));
    assert!(timeline.contains("snapCandidates(clipDuration(), timelineMarkerData().timelineMarkers"));
}

#[test]
fn timeline_view_and_trim_controls_are_wired() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    // The whole-clip navigator sits between the ruler and the export row.
    let metadata_panel = html
        .find("id=\"game-metadata-panel\"")
        .expect("metadata panel");
    let metadata_fields = html
        .find("id=\"game-metadata-fields\"")
        .expect("metadata fields");
    let trim_toggle = html.find("id=\"trim-mode-toggle\"").expect("trim toggle");
    let trim_action_panel = html
        .find("id=\"trim-action-panel\"")
        .expect("trim action panel");
    let timeline_footer_row = html
        .find("class=\"timeline-footer-row\"")
        .expect("timeline footer row");
    let timeline_stack = html
        .find("class=\"timeline-stack\"")
        .expect("timeline stack");
    let timeline_main = html.find("class=\"timeline-main\"").expect("timeline main");
    let timeline = html.find("id=\"timeline\"").expect("timeline");
    let marker_layer = html.find("id=\"marker-layer\"").expect("marker layer");
    let ruler = html.find("id=\"ruler\"").expect("ruler");
    let audio_track_panel = html
        .find("id=\"audio-track-panel\"")
        .expect("audio track panel");
    let export_row = html.find("class=\"export-row\"").expect("export row");
    assert!(
        metadata_panel < metadata_fields
            && metadata_fields < timeline_stack
            && timeline_stack < timeline_main
            && timeline_main < timeline
            && ruler < timeline_footer_row
            && timeline_footer_row < audio_track_panel
            && audio_track_panel < trim_action_panel
            && trim_action_panel < trim_toggle
            && trim_toggle < export_row,
        "the simple scissors trim control must sit far right in the below-timeline row beside audio tracks"
    );
    assert!(
        !html.contains("class=\"timeline-action-row\""),
        "the timeline should not reserve a separate scissors-only row"
    );
    let trim_toggle_end = html[trim_toggle..]
        .find("</button>")
        .map(|offset| trim_toggle + offset)
        .expect("trim toggle closes");
    let trim_toggle_markup = &html[trim_toggle..trim_toggle_end];
    let trim_label = trim_toggle_markup
        .find("<span id=\"trim-mode-label\">Trim</span>")
        .expect("clip toggle label");
    let trim_icon = trim_toggle_markup.find("<svg").expect("clip toggle scissors");
    assert!(
        trim_label < trim_icon
            && trim_toggle_markup.contains("title=\"Trim this clip (I / O)\"")
            && trim_toggle_markup.contains("aria-label=\"Trim\""),
        "the below-timeline scissors toggle should show Trim to the left of the scissors icon"
    );
    assert!(
        timeline < marker_layer
            && marker_layer < ruler
            && !html.contains("class=\"timeline-rail\""),
        "event markers must live on the timeline band above the attached time ruler"
    );

    assert!(
        timeline_footer_row < export_row,
        "the below-timeline actions must sit above the export row"
    );

    // Every view change routes through the central setter and the pure helpers.
    for required in [
        "function applyView",
        "function maybeFollow",
        "function zoomAtPlayhead",
        "function zoomToSelection",
        "zoomView(",
        "panView(",
        "followView(",
        "snapTime(",
    ] {
        assert!(
            js.contains(required),
            "main.js must wire the timeline through {required}"
        );
    }

    assert!(css.contains(".snapped"), "snap feedback must be styled");
    let metadata_panel_rule = css_rule_body(&css, ".game-metadata-panel");
    let metadata_fields_rule = css_rule_body(&css, ".game-metadata-fields");
    let timeline_footer_row_rule = css_rule_body(&css, ".timeline-footer-row");
    let trim_action_panel_rule = css_rule_body(&css, ".trim-action-panel");
    let deck_status_rule = css_rule_body(&css, ".deck-status");
    let timeline_main_rule = css_rule_body(&css, ".timeline-main");
    let timeline_rule = css_rule_body(&css, "#timeline");
    let timeline_progress_rule = css_rule_body(&css, "#timeline::before");
    let marker_layer_rule = css_rule_body(&css, "#marker-layer");
    let ruler_rule = css_rule_body(&css, ".ruler");
    let ruler_tick_rule = css_rule_body(&css, ".ruler .tick.micro");
    let ruler_lab_rule = css_rule_body(&css, ".ruler .lab");
    let marker_glyph_rule = css_rule_body(&css, ".marker .glyph");
    let marker_image_rule = css_rule_body(&css, ".marker .glyph.img");
    assert!(
        css_decl_value(metadata_panel_rule, "grid-template-columns").is_none()
            && css_decl_value(metadata_fields_rule, "display") == Some("flex")
            && css_decl_value(timeline_footer_row_rule, "display") == Some("flex")
            && css_decl_value(timeline_footer_row_rule, "border-top").is_some()
            && css_decl_value(trim_action_panel_rule, "display") == Some("flex")
            && css_decl_value(trim_action_panel_rule, "justify-content") == Some("flex-end")
            && css_decl_value(deck_status_rule, "margin-left") == Some("auto")
            && css_decl_value(trim_action_panel_rule, "border-top").is_none()
            && css_decl_value(timeline_main_rule, "position").is_some()
            && css_decl_value(timeline_main_rule, "border") == Some("0")
            && css_decl_value(timeline_main_rule, "overflow").is_some()
            && css_decl_value(timeline_rule, "position").is_some()
            && css_decl_value(timeline_rule, "border") == Some("0")
            && css_decl_value(timeline_rule, "background") == Some("transparent")
            && css_decl_value(timeline_progress_rule, "background").is_some()
            && !css.contains("#timeline::after")
            && css_decl_value(marker_layer_rule, "position").is_some()
            && css_decl_value(marker_layer_rule, "pointer-events").is_some()
            && css_decl_value(ruler_rule, "position").is_some()
            && css_decl_value(ruler_rule, "border") == Some("0")
            && css_decl_value(ruler_tick_rule, "height").is_some()
            && css_decl_value(ruler_lab_rule, "position").is_some()
            && css_decl_value(marker_glyph_rule, "width").is_some()
            && css_decl_value(marker_glyph_rule, "height").is_some()
            && css_decl_value(marker_image_rule, "mask").is_some()
            && css_decl_value(marker_image_rule, "filter")
                .is_some_and(|value| value.contains("drop-shadow")),
        "event markers must sit on a borderless timeline band above a dense attached ruler"
    );
    assert!(
        css_decl_value(css_rule_body(&css, "#trim-mode-toggle"), "display") == Some("inline-flex")
            && css_decl_value(css_rule_body(&css, "#trim-mode-toggle"), "color")
                == Some("var(--text)")
            && css_decl_value(css_rule_body(&css, "#trim-mode-toggle"), "width") == Some("auto")
            && css_decl_value(css_rule_body(&css, "#trim-mode-toggle"), "gap") == Some("6px")
            && css_decl_value(css_rule_body(&css, "#trim-mode-toggle svg"), "width")
                == Some("14px"),
        "the simple scissors trim control must read as a compact labeled below-timeline action"
    );
    assert!(
        css_decl_value(css_rule_body(&css, "#trim-mode-toggle"), "position").is_some()
            && css_decl_value(css_rule_body(&css, "#trim-mode-toggle"), "color")
                == Some("var(--text)"),
        "the simple scissors trim control must stay high contrast"
    );
    assert!(
        css_decl_value(
            css_rule_body(&css, "#trim-mode-toggle.active"),
            "background"
        )
        .is_some(),
        "the moved scissors button must still show active trim state outside the deck"
    );
    let render_metadata_panel = js
        .split("function renderGameMetadataPanel")
        .nth(1)
        .and_then(|rest| rest.split("function clipGalleryCardPreview").next())
        .expect("metadata panel renderer");
    assert!(
        render_metadata_panel.contains("const metadataPanel = metadataPanelPolicy(clip);")
            && render_metadata_panel.contains("if (!metadataPanel || !metadataPanel.enabled")
            && render_metadata_panel.contains("panel.hidden = true;")
            && !render_metadata_panel.contains("panel.hidden = legacyTimelineEnabled();"),
        "the metadata bar should return to metadata-only visibility"
    );
    let timeline_preference = js
        .split("function applyTimelineEditorPreference")
        .nth(1)
        .and_then(|rest| rest.split("function setSimpleTrimMode").next())
        .expect("timeline preference function");
    assert!(
        timeline_preference.contains("$(\"trim-action-panel\").hidden = group;"),
        "group playlist mode should hide the below-timeline scissors strip"
    );
    assert!(
        timeline_preference.contains("$(\"trim-mode-label\")")
            && timeline_preference.contains("textContent = simpleTrimMode ? \"Close\" : \"Trim\"")
            && timeline_preference
                .contains("toggle.title = simpleTrimMode ? \"Close trim mode (Esc)\" : \"Trim this clip (I / O)\"")
            && timeline_preference
                .contains("setAttribute(\"aria-label\", simpleTrimMode ? \"Close trim mode\" : \"Trim\")"),
        "the scissors toggle must read Close in trim mode and Trim when idle"
    );
    assert!(
        css.contains(".deck:not(.simple-trim-active) #export-clip")
            && css.contains(".deck:not(.simple-trim-active) .trim-readout"),
        "the export clip action must remain scoped to the deck trim-mode state"
    );
    assert!(
        js.contains("const minorStep = step / 10;")
            && js.contains("const isHalf =")
            && js.contains("tick.className = isHalf ? \"tick minor\" : \"tick micro\";"),
        "the time ruler must add Outplayed-style dense ticks between major labels"
    );
    assert!(
        js.contains("MARKER_LEAD_S = 1")
            && js.contains("seekTo(markerTime - MARKER_LEAD_S, { keepGameEventSelection: true });")
            && js.contains("seekTo(Number(button.dataset.markerTime) - MARKER_LEAD_S);"),
        "clicking timeline and event-rail markers must start one second before the event"
    );
    assert!(
        !css.contains(".marker-death .glyph.img") && !css.contains("190% no-repeat"),
        "normalized marker PNGs must not need per-kind timeline mask scaling"
    );
    assert!(
        css.contains(".marker .glyph.img")
            && css.contains("mask: var(--marker-img) center / contain no-repeat;\n  filter: drop-shadow(0 1px 1px rgba(var(--scrim-a-rgb), 0.9));"),
        "timeline marker image glyphs must use the same single shadow as event rail icons"
    );
}

#[test]
fn timeline_marker_pngs_have_matching_alpha_height() {
    let marker_asset_dirs = [
        "ui/assets/markers",
        "plugin-seeds/league_of_legends/assets/markers",
    ];
    let marker_names = [
        "assist.png",
        "baron.png",
        "death.png",
        "dragon.png",
        "kill.png",
        "turret.png",
    ];

    for asset_dir in marker_asset_dirs {
        for name in marker_names {
            let (canvas, visible) = marker_png_alpha_bounds(asset_dir, name);
            assert_eq!(
                canvas,
                (320, 320),
                "{asset_dir}/{name} canvas must match the other timeline markers"
            );
            assert_eq!(
                visible.1, 280,
                "{asset_dir}/{name} visible alpha height must match the other timeline markers"
            );
        }
    }

    let css = styles_css();
    assert!(
        !css.contains(".game-event-rail ol button.marker-kill .game-event-kind-icon img")
            && !css.contains(".game-event-rail ol button.marker-death .game-event-kind-icon img"),
        "normalized marker PNGs must not need per-kind event rail image sizing"
    );
}

#[test]
fn league_event_rail_pngs_have_matching_alpha_height() {
    let event_rail_icon_names = [
        "baron.png",
        "death.png",
        "dragon.png",
        "kill.png",
        "turret.png",
    ];

    for name in event_rail_icon_names {
        let (canvas, visible) =
            marker_png_alpha_bounds("plugin-seeds/league_of_legends/assets/event-rail", name);
        assert_eq!(
            canvas,
            (320, 320),
            "league event rail {name} canvas must match the other match event icons"
        );
        assert_eq!(
            visible.1, 280,
            "league event rail {name} visible alpha height must match the other match event icons"
        );
    }
}

#[test]
fn league_event_rail_minion_actor_pngs_are_square_portraits() {
    for name in ["minion-100.png", "minion-200.png"] {
        assert_eq!(
            png_dimensions("plugin-seeds/league_of_legends/assets/event-rail", name),
            (128, 128),
            "league event rail {name} must stay a square portrait for non-player actor slots"
        );
    }
}

#[test]
fn no_native_browser_dialogs() {
    let js = main_js();
    let css = styles_css();
    let html = index_html();
    // window.confirm/alert render browser chrome ("tauri.localhost says") —
    // use the in-app #confirm-dialog instead.
    for banned in ["confirm(", "alert("] {
        assert!(
            !js.contains(banned),
            "main.js must not call native {banned}…) — use the in-app dialog"
        );
    }

    assert!(
        js.contains("document.addEventListener(\"contextmenu\", (ev) => {")
            && js.contains("ev.preventDefault();")
            && js.contains("showClipContextMenu(ev, c)")
            && js.contains("showCloudClipContextMenu(ev, entry)")
            && js.contains("$(\"clip-menu-select\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-play\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-open-cloud-page\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-copy-cloud-link\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-copy\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-copy-shareable\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-upload\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-rename\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-rename-file\").addEventListener(\"click\"")
            && js.contains("$(\"clip-menu-delete\").addEventListener(\"click\"")
            && js.contains("function beginClipRename")
            && js.contains("function openRenameFileDialog")
            && js.contains("await invoke(\"rename_clip\"")
            && js.contains("await invoke(\"rename_clip_file\"")
            && app_rs().contains("crate::library::rename_clip")
            && app_rs().contains("crate::library::rename_clip_file")
            && index_html().contains("id=\"clip-menu-rename-file\"")
            && index_html().contains("id=\"rename-file-dialog\"")
            && index_html().contains("id=\"rename-file-input\"")
            && js.contains("clipKind(c)")
            && !js.contains("clipKind(c.name)")
            && css.contains(".clip-title-edit")
            && css.contains(".context-menu button[hidden]")
            && css.contains("#rename-file-dialog")
            && css.contains(".context-menu button.danger-text"),
        "native context menus must be suppressed and library rows must expose an app-owned clip menu"
    );

    let select = html.find("id=\"clip-menu-select\"").unwrap();
    let play = html.find("id=\"clip-menu-play\"").unwrap();
    let rename_file = html.find("id=\"clip-menu-rename-file\"").unwrap();
    let copy = html.find("id=\"clip-menu-copy\"").unwrap();
    let copy_shareable = html.find("id=\"clip-menu-copy-shareable\"").unwrap();
    let delete = html.find("id=\"clip-menu-delete\"").unwrap();
    assert!(
        select < play && copy_shareable < copy && copy < rename_file && rename_file < delete,
        "Select should lead the library clip menu; Share (copy) actions sit before Organize (rename), and Delete is last"
    );
}

#[test]
fn controls_have_custom_range_and_scrollbar_skin() {
    let css = styles_css();
    let js = main_js();

    assert!(
        css.contains("::-webkit-slider-thumb") && css.contains("::-moz-range-thumb"),
        "range inputs should use Clipline slider styling instead of native defaults"
    );
    assert!(
        css.contains("scrollbar-width: thin") && css.contains("scrollbar-color"),
        "scrollable areas should use the app scrollbar styling"
    );
    assert!(
        css.contains("--range-progress") && js.contains("syncRangeProgress"),
        "slider fill must stay synced to the current value"
    );
    assert!(
        css.contains("background-position: right 12px center")
            && css.contains("-webkit-appearance: none"),
        "select arrows should use the app inset instead of the native edge-hugging arrow"
    );
}

#[test]
fn card_kind_badges_keep_text_optically_centered() {
    let css = styles_css();
    let js = main_js();

    assert!(
        js.matches("kindLabel.className = \"card-kind-label\"")
            .count()
            >= 2,
        "card kind badge labels must be addressable separately from their icons"
    );

    let label_rule = css_rule_body(&css, ".card-kind-label");
    assert_eq!(
        css_decl_value(label_rule, "display"),
        Some("block"),
        "badge text should use a tight block line box inside the flex pill"
    );
    assert_eq!(
        css_decl_value(label_rule, "line-height"),
        Some("1"),
        "badge text should not inherit loose font line-height metrics"
    );

    assert!(
        !css.contains(".card-kind.session .card-kind-label"),
        "badge label centering should come from shared text metrics, not a session-only nudge"
    );
}

#[test]
fn support_retains_live_memory_usage() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    assert!(
        html.split("id=\"settings-panel-support\"").nth(1).unwrap().contains("id=\"memory-usage\""),
        "Support must show Clipline's own RAM usage"
    );
    assert!(
        html.contains("id=\"memory-children\""),
        "child-process memory needs its own element so the app figure stays unblended"
    );
    assert!(
        js.contains("memory_status"),
        "memory indicator must use the backend sampler"
    );
    assert!(
        js.contains("if (!document.hidden && captureForegroundWork()) refreshMemoryUsage()")
            && js.contains("visibilitychange"),
        "memory polling must pause while hidden and refresh when visible again"
    );
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let webview = fs::read_to_string(source_root.join("app/webview.rs")).expect("read app/webview.rs");
    assert!(
        webview.contains("async fn memory_status(")
            && webview.contains("State<'_, crate::memory::MemorySampler>"),
        "memory_status must use the managed asynchronous sampler"
    );
    let memory = fs::read_to_string(source_root.join("memory.rs")).expect("read memory.rs");
    assert!(
        memory.contains("spawn_blocking") && memory.contains("tokio::sync::Mutex"),
        "the process-tree walk must run on the blocking pool and coalesce callers"
    );
    assert!(
        css.contains(".memory-usage") && css.contains("font-variant-numeric: tabular-nums"),
        "memory usage should have stable numeric styling"
    );
    assert!(
        css.contains(".memory-children[hidden] { display: none; }"),
        "a display rule on the child line would otherwise defeat the [hidden] attribute"
    );
    assert!(
        js.contains("process_private_working_set_bytes")
            && js.contains("children_private_working_set_bytes"),
        "the meter must read the split fields, not the blended tree total"
    );
}

#[test]
fn rail_gives_replay_buffer_its_own_text_status() {
    let html = index_html();
    assert!(html.contains("id=\"rail-buffer-state\" role=\"status\""));
    assert!(html.contains("id=\"rail-buffer-length\""));
}

#[test]
fn rail_buffer_label_fits_the_rail_and_keeps_its_full_meaning() {
    let html = index_html();
    let css = styles_css();
    let js = read_ui_js("settings-capture.js");
    // The rail is 64px wide (~59px for text at 11px Segoe UI): "Buffer live"
    // measured 57px and "Waiting for game" wrapped to two lines. Visible
    // labels are one short word; the live region still announces the full
    // phrase through a visually hidden prefix, and the tooltip spells it out.
    let state = &html[html.find("id=\"rail-buffer-state\"").unwrap()..];
    let state = &state[..state.find("id=\"rail-buffer-length\"").unwrap()];
    assert!(state.contains("<span class=\"sr-only\">Replay buffer: </span>"));
    assert!(state.contains("id=\"rail-buffer-label\""));
    assert!(js.contains(
        "const shortLabel = { blocked: \"Disk full\", live: \"Live\", waiting: \"Waiting\", off: \"Off\" }[state];"
    ));
    assert!(js.contains("$(\"rail-buffer-label\")") && js.contains("bufferState.title = "));
    assert_eq!(
        css_decl_value(css_rule_body(&css, "#rail-buffer-state {"), "white-space"),
        Some("nowrap")
    );
    let sr_only = css_rule_body(&css, ".sr-only");
    assert_eq!(css_decl_value(sr_only, "position"), Some("absolute"));
    assert!(sr_only.contains("clip-path: inset(50%)"));
}

#[test]
fn gallery_header_shows_library_storage_usage() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    assert!(
        html.contains("id=\"gallery-count\"")
            && html.contains("id=\"gallery-storage-used\"")
            && html.contains("id=\"gallery-storage-policy\"")
            && html.contains("class=\"gallery-stats\""),
        "gallery header should group clip count and storage so they wrap as whole phrases"
    );
    assert!(
        js.contains("$(\"gallery-storage-used\").textContent")
            && js.contains("const quotaGb = s.quota_bytes == null")
            && js.contains("fmtLibraryStorageUsage(s.total_bytes, quotaGb)"),
        "refreshStorage should render total library bytes and configured quota from storage_status into the gallery header"
    );
    assert!(
        css.contains(".gallery-storage-used")
            && css.contains("white-space: nowrap")
            && css.contains(".gallery-stats"),
        "storage usage should stay on one line and wrap as a unit with the clip count"
    );
    assert!(read_ui_js("settings.js").contains("function openStorageSettings()"));
    assert!(js.contains("$(\"gallery-storage-policy\").addEventListener(\"click\", openStorageSettings)"));
}

#[test]
fn gallery_renders_one_bounded_page_for_local_and_cloud_sources() {
    let html = index_html();
    let library = library_js();
    let app_core = read_ui_js("app-core.js");
    let css = styles_css();

    for required in [
        "id=\"gallery-pagination\"",
        "id=\"gallery-page-prev\"",
        "id=\"gallery-page-label\"",
        "id=\"gallery-page-next\"",
    ] {
        assert!(
            html.contains(required),
            "bounded gallery markup must include `{required}`"
        );
    }
    assert!(
        app_core.contains("galleryPageState = GalleryWindowCore.initialState()")
            && app_core.contains("POSTER_CACHE_LIMIT = 120"),
        "gallery state must start from the pure window core with a finite poster cache"
    );

    let local = js_function_body(&library, "renderClips");
    let local_page = js_function_body(&library, "renderLocalPage");
    assert!(js_function_body(&library, "changeGalleryPage").contains("renderLocalPage("));
    assert!(
        local_page.contains("GalleryWindowCore.windowGroups(groups, galleryPageState)")
            && local_page.contains("for (const group of page.groups)")
            && local_page.contains("for (const c of group.items)"),
        "local rendering must only create cards from the current grouped page"
    );
    let cloud = js_function_body(&library, "renderCloudClips");
    assert!(
        cloud.contains("GalleryWindowCore.windowItems(filtered, galleryPageState)")
            && cloud.contains("for (const entry of page.items)"),
        "cloud rendering must only create cards from the current page"
    );
    // One unit per number: the header counts clips, the page window counts cards
    // (a group is one card). The pagination bar shows only "Page N of M"; the
    // range and its unit live in the tooltip / accessible name, and the header
    // count's tooltip names clips, so the two never read as a disagreement.
    let pagination = js_function_body(&library, "syncGalleryPagination");
    assert!(
        pagination.contains("GalleryWindowCore.pageLabel(page, unit)")
            && pagination.contains("labelEl.title = label.detail")
            && pagination.contains("pagination.setAttribute(")
            && !pagination.contains("page.start + 1"),
        "pagination must show only the page and name the range's unit in its tooltip and aria-label"
    );
    assert!(
        local_page.contains("syncGalleryPagination(page);")
            && cloud.contains("syncGalleryPagination(page, \"clip\");")
            && local.contains("$(\"gallery-count\").title")
            && cloud.contains("$(\"gallery-count\").title"),
        "local pages are cards, cloud pages are clips, and both header counts name their unit"
    );
    assert!(
        library.contains("GalleryWindowCore.updateState(galleryPageState")
            && library.contains("function groupedGalleryIdentity(")
            && library.contains("function changeGalleryPage(delta)"),
        "source, filter, grouping, and data identities must reset or clamp pagination"
    );
    let identity = js_function_body(&library, "groupedGalleryIdentity");
    assert!(
        identity.contains("firstItem")
            && identity.contains("lastItem")
            && identity.contains("maxModifiedUnix")
            && !identity.contains("for ("),
        "page identity must use precomputed collection boundaries without rescanning groups or clips"
    );
    assert!(
        js_function_body(&library, "selectAllVisible")
            .contains("selectedClipPaths.set(GalleryWindowCore.clipPathKey(path), path)")
            && !js_function_body(&library, "selectAllVisible").contains("selectedClipPaths.clear()"),
        "selecting a page must retain path-keyed selections made on other pages"
    );
    for required in [
        ".gallery-pagination",
        ".gallery-pagination[hidden] { display: none; }",
        "grid-template-rows: auto auto minmax(0, 1fr) auto;",
    ] {
        assert!(
            css.contains(required),
            "pagination must have a stable, non-scrolling layout through `{required}`"
        );
    }
}

#[test]
fn gallery_releases_off_page_images_and_bounds_poster_state() {
    let library = library_js();
    let cloud = read_ui_js("cloud.js");

    let release = js_function_body(&library, "releaseGalleryRoot");
    assert!(
        release.contains("img.removeAttribute(\"src\");")
            && release.contains("root.replaceChildren();"),
        "changing pages/sources must release decoded images and detached card DOM"
    );
    let begin = js_function_body(&library, "beginBoundedGalleryRender");
    assert!(
        begin.contains("posterObserver.disconnect()")
            && begin.contains("posterWorkQueue = [];")
            && begin.contains("releaseGalleryRoot($(\"gallery-grid\"))")
            && begin.contains("releaseGalleryRoot($(\"cloud-gallery-grid\"))"),
        "each render must invalidate poster observation and clear both source roots"
    );

    let local_card = js_function_body(&library, "clipCard");
    let cloud_card = js_function_body(&library, "cloudClipCard");
    assert!(
        local_card.contains("observePoster(c.path, thumb)")
            && !local_card.contains("posterCacheGet(")
            && cloud_card.contains("observeCloudThumbnail(entry, thumb)"),
        "cached and uncached local/cloud images must use the same viewport gate"
    );
    let set_cache = js_function_body(&library, "posterCacheSet");
    assert!(
        set_cache.contains("GalleryWindowCore.cacheSet(")
            && set_cache.contains("POSTER_CACHE_LIMIT")
            && set_cache.contains("posterUnavailableUntil")
            && library.contains("GalleryWindowCore.cacheGet(posterCache, key)"),
        "poster URL and unavailable entries must use the pure tested bounded LRU helper"
    );
    let local_paths = js_function_body(&library, "localClipPaths");
    let prune_local = js_function_body(&library, "pruneLocalPosterCache");
    let load_local = js_function_body(&library, "loadCardPoster");
    assert!(
        local_paths.contains("new Set()")
            && local_paths.contains("GalleryWindowCore.clipPathKey")
            && prune_local.contains("paths.has(GalleryWindowCore.clipPathKey(key))")
            && load_local.contains("localClipPaths(clipsCache).has(")
            && !load_local.contains("clipsCache.some("),
        "poster membership must use one normalized path index instead of scanning every clip per card"
    );
    for required in [
        "function pruneLocalPosterCache(clips)",
        "function pruneCloudPosterCache(entries)",
        "function clearCloudPosterCache()",
        "pruneLocalPosterCache(clipsCache);",
        "POSTER_WORK_LIMIT = 2",
    ] {
        assert!(
            library.contains(required),
            "poster memory/work bounds must include `{required}`"
        );
    }
    assert!(
        cloud.contains("clearCloudPosterCache();")
            && cloud.contains("pruneCloudPosterCache(cloudClipsCache);")
            && cloud.contains("${CLOUD_POSTER_CACHE_PREFIX}${cloudAccountKey()}"),
        "cloud poster keys must be account-scoped and pruned on reset/refresh"
    );
}

#[test]
fn library_has_cloud_source_tab() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();

    for required in [
        "id=\"gallery-source-tabs\"",
        "data-gallery-source=\"local\"",
        "data-gallery-source=\"cloud\"",
        "id=\"cloud-gallery-grid\"",
    ] {
        assert!(
            html.contains(required),
            "library markup must include cloud source tab contract `{required}`"
        );
    }
    for required in [
        "gallerySource = \"local\"",
        "function renderCloudClips()",
        "function cloudLocalClipForEntry(entry)",
        "function openCloudEntryInApp(entry)",
        "function cloudRecordUploaded(record)",
        "function cloudShareUrl(record)",
        "function showCloudClipContextMenu(ev, entry)",
        "function observeCloudThumbnail(entry, thumb)",
        "function loadCloudThumbnail(entry, thumb)",
        "cloudThumbnailInflight = new Map()",
        "const request = { type: \"cloud-thumbnail\", entry }",
        "posterQueue.set(thumb, request)",
        "cloudClipsCache = []",
        "function loadCloudClips",
        "if (gallerySource === \"cloud\") renderCloudClips();",
        "if (cloudClipsError && !force) return;",
        "error.className = \"gallery-empty cloud-error\"",
        "function isCloudOnlyReviewClip(clip = currentClip)",
        "function syncReviewLocalActions()",
        "invoke(\"list_cloud_clips\")",
        "invoke(\"cache_cloud_clip_media\"",
        "invoke(\"cloud_clip_thumbnail\"",
        "invoke(\"open_cloud_clip\"",
        "PlayerCore.cloudLibraryEntries",
        "localClip ? clipCard(localClip) : cloudClipCard(entry)",
        "showCloudClipContextMenu(ev, entry)",
        "$(\"clip-menu-open-cloud-page\").disabled = !entry.remote_clip_id",
        "$(\"clip-menu-copy-cloud-link\").hidden = !cloudShareUrl(entry)",
        "cloudShareUrl(entry) || \"No public share link\"",
        "session: entry.remote_clip_id",
        "Open cloud page — no public share link",
        "$(\"cloud-gallery-grid\")",
        "querySelectorAll(\"#gallery-source-tabs .source-tab\")",
    ] {
        assert!(
            js.contains(required),
            "main.js must wire cloud library behavior through `{required}`"
        );
    }
    assert!(
        !js.contains("actions.className = \"card-actions\""),
        "cloud-only cards should not render inline Play/Open/Copy buttons"
    );
    let player_core = player_core_js();
    assert!(
        player_core.contains("if (!clip || (!clip.remote_clip_id && !clip.remote_url)) continue;")
            && player_core.contains(
                "if (!record || (!record.remote_clip_id && !record.remote_url)) return false;"
            )
            && player_core.contains("remote_url: String(clip.remote_url || \"\")")
            && player_core.contains("remote_url: String(record.remote_url || \"\")"),
        "private cloud entries must remain addressable by remote identity without a share URL"
    );
    for required in [
        "POSTER_UNAVAILABLE = Symbol(\"poster unavailable\")",
        "function markPosterUnavailable(path)",
        ".card-markers",
        "img.addEventListener(\"error\", () => {",
        "img.remove();",
        "if (onError) onError();",
        "posterCacheSet(path, POSTER_UNAVAILABLE);",
        "if (cached === POSTER_UNAVAILABLE) return Promise.resolve();",
        "POSTER_UNAVAILABLE_RETRY_MS = 30_000",
        "Date.now() >= retryAt",
        "if (!isForegroundWorkCurrent(lifecycleWork)) return;",
        "GalleryWindowCore.posterRuntimeUnavailable(error)",
        "function retryUnavailablePosters()",
        "value === POSTER_UNAVAILABLE",
        "!String(key).startsWith(CLOUD_POSTER_CACHE_PREFIX)",
        "posterCacheDelete(key);",
        "loadCardPoster(path, thumb)",
        "observePoster(c.path, thumb)",
        "paint(cached);",
        "insertThumbMedia(thumb, makePosterImg(url,",
    ] {
        assert!(
            js.contains(required),
            "local clip thumbnails must safely cache poster failures and preserve overlays through `{required}`"
        );
    }
    for forbidden in [
        "function makePosterFallbackVideo(",
        "function showPosterFallback(",
        "video.className = \"card-thumb-img\"",
        "img.addEventListener(\"error\", () => onError && onError())",
        "thumb.appendChild(makePosterImg(cached))",
    ] {
        assert!(
            !js.contains(forbidden),
            "thumbnail fallbacks must not keep source media open or bypass overlay-safe insertion via `{forbidden}`"
        );
    }
    for required in [
        "id=\"poster-runtime-warning\"",
        "id=\"poster-runtime-install\"",
        "optional FFmpeg component",
    ] {
        assert!(
            html.contains(required),
            "missing thumbnail runtime must expose actionable UI through `{required}`"
        );
    }
    assert!(
        js.contains("$(\"poster-runtime-install\").addEventListener(\"click\"")
            && js.contains("installFfmpegForPosters()"),
        "the thumbnail runtime warning must expose the managed FFmpeg installer"
    );
    assert!(
        css.contains(".poster-runtime-warning[hidden] { display: none; }")
            && css.contains("pointer-events: auto;"),
        "the actionable runtime warning must obey hidden state and accept clicks"
    );
    for required in [
        ".gallery-source-tabs",
        ".gallery-source-tabs[hidden]",
        ".source-tab.active",
        ".cloud-gallery-grid",
        ".cloud-card",
        ".cloud-card-placeholder > svg",
        ".gallery-empty.cloud-error",
    ] {
        assert!(
            css.contains(required),
            "cloud library tab should have stable styling for `{required}`"
        );
    }
    assert!(
        app_rs().contains("crate::cloud::list_cloud_clips"),
        "native command registry must expose list_cloud_clips for the Cloud library tab"
    );
    assert!(
        app_rs().contains("crate::cloud::open_cloud_clip"),
        "native command registry must expose open_cloud_clip for Cloud card links"
    );
}

#[test]
fn signed_out_users_do_not_see_cloud_action_chrome() {
    let html = index_html();
    let css = styles_css();
    let cloud = read_ui_js("cloud.js");
    let library = library_js();
    let review = review_js();
    let main = read_ui_js("main.js");

    let tabs_start = html
        .find("<nav id=\"gallery-source-tabs\"")
        .expect("library source tabs");
    let tabs_end = html[tabs_start..]
        .find('>')
        .map(|offset| tabs_start + offset)
        .expect("library source tabs open tag");
    assert!(
        html[tabs_start..=tabs_end].contains("hidden"),
        "Local/Cloud switcher must start hidden until a cloud session exists"
    );

    let upload_start = html
        .find("<button id=\"upload-clip\"")
        .expect("review upload button");
    let upload_end = html[upload_start..]
        .find('>')
        .map(|offset| upload_start + offset)
        .expect("review upload button open tag");
    assert!(
        html[upload_start..=upload_end].contains("hidden"),
        "review upload button must start hidden until a cloud session exists"
    );

    assert!(
        css.contains(".gallery-source-tabs[hidden] { display: none; }"),
        "inline-flex Local/Cloud tabs must honor the hidden attribute"
    );

    let fill = js_function_body(&cloud, "fillCloudSettings");
    let chrome = js_function_body(&cloud, "syncCloudSignedInChrome");
    let visible = js_function_body(&cloud, "cloudUploadControlVisible");
    assert!(
        fill.contains("syncCloudSignedInChrome(cloud)")
            && chrome.contains("tabs.hidden = !connected")
            && chrome.contains("if (!connected && gallerySource === \"cloud\")")
            && chrome.contains("gallerySource = \"local\"")
            && visible.contains("cloudConnected() || Boolean(uploaded)"),
        "cloud session chrome must hide the library source switcher when signed out"
    );

    let upload_btn = js_function_body(&review, "syncUploadClipButton");
    assert!(
        upload_btn.contains("btn.hidden = !cloudUploadControlVisible(uploaded)")
            && !upload_btn.contains("btn.hidden = false"),
        "review upload control must hide when signed out unless the clip is already uploaded"
    );

    let menu = js_function_body(&library, "showClipContextMenu");
    assert!(
        menu.contains("upload.hidden = !cloudUploadControlVisible(uploaded)")
            && !menu.contains("upload.hidden = false"),
        "library Upload menu item must hide when signed out unless the clip is already uploaded"
    );

    let click_start = main
        .find("$(\"gallery-source-tabs\").addEventListener(\"click\"")
        .expect("gallery source tabs must have a click handler");
    let click_end = main[click_start..]
        .find("$(\"gallery-select-toggle\")")
        .map(|offset| click_start + offset)
        .expect("gallery source handler must precede the selection handler");
    assert!(
        main[click_start..click_end]
            .contains("tab.dataset.gallerySource === \"cloud\" && !cloudConnected()"),
        "Cloud tab clicks must no-op while signed out"
    );
}

#[test]
fn cloud_upload_state_matches_legacy_windows_canonical_paths() {
    let js = main_js();
    for required in [
        "function cloudUploadRecordForPath(path)",
        "PlayerCore.sameClipPath(record.path, path)",
        "PlayerCore.sameClipPath(clip.path, entry.path)",
        "PlayerCore.sameClipPath(record.path, oldPath)",
    ] {
        assert!(
            js.contains(required),
            "cloud UI path pairing must use equivalent Windows paths through `{required}`"
        );
    }
}

#[test]
fn cloud_library_loader_guards_every_async_result_and_force_supersedes() {
    let cloud = read_ui_js("cloud.js");
    let loader = js_function_body(&cloud, "loadCloudClips");
    assert!(loader.contains("cloudClipsLoading && !force"));
    assert!(loader.contains("cloudClipsRequestGate.begin(accountKey)"));
    assert!(loader.contains("cloudClipsRequestGate.isCurrent(request, cloudAccountKey())"));
    assert!(!loader.contains("if (cloudClipsLoading) return"));

    let await_result = loader.find("await invoke(\"list_cloud_clips\")").unwrap();
    let success_guard = loader[await_result..]
        .find("if (!isCurrent()) return;")
        .map(|offset| await_result + offset)
        .unwrap();
    let success_publish = loader.find("cloudClipsCache = result").unwrap();
    let success_loaded = loader.find("cloudClipsLoaded = true;").unwrap();
    let catch_start = loader.find("} catch (error) {").unwrap();
    assert!(await_result < success_guard);
    assert!(success_guard < success_publish);
    assert!(success_publish < success_loaded);
    assert!(success_loaded < catch_start);

    let error_guard = loader[catch_start..]
        .find("if (!isCurrent()) return;")
        .map(|offset| catch_start + offset)
        .unwrap();
    let error_publish = loader.find("cloudClipsError = String(error);").unwrap();
    let finally_start = loader.find("} finally {").unwrap();
    assert!(catch_start < error_guard);
    assert!(error_guard < error_publish);
    assert!(error_publish < finally_start);

    let finally_guard = loader[finally_start..]
        .find("if (!isCurrent()) return;")
        .map(|offset| finally_start + offset)
        .unwrap();
    let loading_clear = loader.find("cloudClipsLoading = false;").unwrap();
    let final_render = loader[loading_clear..]
        .find("if (gallerySource === \"cloud\") renderClips();")
        .map(|offset| loading_clear + offset)
        .unwrap();
    assert!(finally_start < finally_guard);
    assert!(finally_guard < loading_clear);
    assert!(loading_clear < final_render);

    let html = index_html();
    let cloud_core = html.find("src=\"cloud-core.js\"").unwrap();
    let app_core = html.find("src=\"app-core.js\"").unwrap();
    assert!(cloud_core < app_core);
}

#[test]
fn cloud_tab_click_forces_authoritative_refresh() {
    let main = read_ui_js("main.js");
    let click_start = main
        .find("$(\"gallery-source-tabs\").addEventListener(\"click\"")
        .expect("gallery source tabs must have a click handler");
    let click_end = main[click_start..]
        .find("$(\"gallery-select-toggle\")")
        .map(|offset| click_start + offset)
        .expect("gallery source handler must precede the selection handler");
    let click = &main[click_start..click_end];
    assert!(click.contains("loadCloudClips({ force: true })"));
    assert!(
        click.find("loadCloudClips({ force: true })") < click.find("renderClips()"),
        "Cloud selection must start its forced request before generic rendering can request cached data"
    );

    let cloud = read_ui_js("cloud.js");
    let records = js_function_body(&cloud, "cloudLibraryRecords");
    assert!(
        records.contains("cloudListAuthoritative")
            && records.contains("cloudClipsLoaded")
            && records.contains("cloudClipsLoading")
            && records.contains("cloudClipsCache,"),
        "the renderer must distinguish an authoritative server response from an uninitialized cache"
    );
    assert!(
        !records.contains("Boolean(cloudClipsError)"),
        "a failed refresh must preserve cached completed uploads"
    );
}

#[test]
fn rail_profile_identity_change_resets_and_refetches_cloud_library() {
    let cloud = read_ui_js("cloud.js");
    let sync = js_function_body(&cloud, "syncRailProfile");
    assert!(
        sync.contains("const lifecycleWork = captureForegroundWork();")
            && sync.contains("refreshRailProfileIdentity(key, lifecycleWork)")
            && sync.contains("loadRailProfileAvatar(key, name, lifecycleWork)"),
        "profile and avatar requests must capture the same foreground lifecycle generation"
    );
    let refresh = js_function_body(&cloud, "refreshRailProfileIdentity");
    assert!(
        refresh.contains("if (!lifecycleWork) return;")
            && refresh.contains("!isForegroundWorkCurrent(lifecycleWork)"),
        "a profile response captured before backgrounding must not mutate account or DOM state"
    );
    let capture = refresh
        .find("const previousAccountKey = cloudAccountKey()")
        .expect("profile refresh must capture the account before mutation");
    let mutation = refresh
        .find("cloud.connected_user_id = profile.user_id || cloud.connected_user_id")
        .expect("profile refresh must update the canonical connected user id");
    let identity_change = refresh
        .find(concat!(
            "if (cloudAccountKey() !== previousAccountKey) {\n",
            "      resetCloudClipsCache();\n",
            "      if (gallerySource === \"cloud\") loadCloudClips({ force: true });\n",
            "    }",
        ))
        .expect("identity change must reset and force-refetch the active cloud gallery");

    assert!(capture < mutation && mutation < identity_change);

    let avatar = js_function_body(&cloud, "loadRailProfileAvatar");
    assert!(
        avatar.contains("if (!lifecycleWork) return;")
            && avatar.contains("!isForegroundWorkCurrent(lifecycleWork)")
            && avatar.contains("request !== railProfileAvatarRequest")
            && avatar.contains("key !== railProfileAvatarKey"),
        "an avatar response must satisfy lifecycle, request, and account identity gates before attaching its data URL"
    );
}

#[test]
fn every_classic_ui_script_parses() {
    // String contracts can't see a syntax error, and one broken script
    // silently drops every function it defines from the page.
    use boa_engine::{Context, Script, Source};
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut scripts: Vec<_> = fs::read_dir(&ui)
        .expect("read ui/")
        .map(|entry| entry.expect("ui entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "js"))
        .collect();
    scripts.sort();
    assert!(scripts.len() > 10, "found the UI scripts");
    let mut context = Context::default();
    for path in scripts {
        let source = fs::read_to_string(&path).expect("read script");
        if let Err(error) = Script::parse(Source::from_bytes(&source), None, &mut context) {
            panic!("{} does not parse: {error}", path.display());
        }
    }
}

#[test]
fn custom_game_picker_shows_window_cards_with_queued_previews() {
    let html = index_html();
    let settings = settings_js();
    let css = styles_css();
    let backend = read_src_tree(&["app/commands.rs", "games.rs"]);

    let core = html
        .find(r#"<script src="window-picker-core.js"></script>"#)
        .expect("window picker core is loaded");
    let games = html
        .find(r#"<script src="settings-ffmpeg-games.js"></script>"#)
        .expect("games settings script is loaded");
    assert!(core < games, "the core must load before the code that uses it");
    assert!(html.contains("Pick a game window"), "picker explains what to pick");

    let render = js_function_body(&settings, "renderGameWindows");
    for card_part in [
        r#""game-window-card""#,
        r#""game-window-preview""#,
        r#""game-window-icon""#,
        "win.exe_name",
    ] {
        assert!(render.contains(card_part), "window card is missing {card_part}");
    }
    assert!(
        !render.contains("PID ${win.process_id}"),
        "cards stay readable; process details move to the tooltip"
    );

    let refresh = js_function_body(&settings, "refreshGameWindows");
    assert!(refresh.contains("WindowPickerCore.begin(windowPreviews, windows)"));
    assert!(refresh.contains("loadGameWindowIcons("));
    assert!(refresh.contains("pumpWindowPreviews()"));

    let pump = js_function_body(&settings, "pumpWindowPreviews");
    for step in [
        "WindowPickerCore.next(windowPreviews)",
        r#"invoke("window_preview", { handle: request.handle, processId: request.processId })"#,
        "WindowPickerCore.finish(windowPreviews, request)",
    ] {
        assert!(pump.contains(step), "preview pump is missing {step}");
    }

    let icons = js_function_body(&settings, "loadGameWindowIcons");
    assert!(icons.contains("WindowPickerCore.iconProcessIds("));
    assert!(icons.contains(r#"invoke("extract_window_icon", { processId })"#));

    // Escape and any other native close go through the same cleanup as
    // Cancel, and the pump never starts a capture for a closed picker.
    assert!(main_js().contains(
        r#"$("game-window-picker-dialog").addEventListener("close", hideGameWindowPicker);"#
    ));
    assert!(pump.contains(r#"!$("game-window-picker-dialog").open"#));
    assert!(
        refresh.contains("windowPreviews = WindowPickerCore.abandon(windowPreviews);"),
        "a failed listing abandons the previous queue"
    );

    for abandon_site in ["hideGameWindowPicker", "releaseBackgroundSettingsUi"] {
        assert!(
            js_function_body(&settings, abandon_site)
                .contains("windowPreviews = WindowPickerCore.abandon(windowPreviews);"),
            "{abandon_site} must abandon queued previews"
        );
    }

    for rule in [".game-window-list", ".game-window-card", ".game-window-preview"] {
        assert!(css.contains(rule), "missing picker style {rule}");
    }
    assert!(
        backend.contains("pub(crate) fn window_preview(handle: isize, process_id: u32)")
            && backend.contains("listed_for_preview(&windows, handle, process_id)"),
        "previews only capture a window listed now with the same owner"
    );
    assert!(
        backend.contains("#[crate::ipc::command(async)]\npub(crate) fn extract_window_icon"),
        "icon extraction runs off the main thread"
    );
}

#[test]
fn games_ui_wires_detection_commands() {
    let js = main_js();

    for required in [
        "await invoke(\"list_game_plugins\")",
        "await invoke(\"list_game_windows\")",
        "listen(\"game-detection\"",
        "if (captureForegroundWork()) loadGamePlugins();",
        "var detectedGameCandidates = []",
        "var selectedDetectedGameIds = new Set()",
        "var detectedGamesScanId = 0",
        "await invoke(\"detect_installed_games\", { existingCustomGames: customGames })",
        "const scanId = ++detectedGamesScanId",
        "$(\"detected-games-dialog\").showModal()",
        "scanId !== detectedGamesScanId",
        "!$(\"detected-games-dialog\").open",
        "detectedGamesScanId += 1",
        "const addableKeys = new Set(addable.map(detectedGameKey))",
        "selectedDetectedGameIds = new Set([...selectedDetectedGameIds].filter((key) => addableKeys.has(key)))",
        "function uniqueCustomGameId",
        "const usedIds = new Set(customGames.map((game) => game.id))",
        ".map((candidate) => customGameFromDetectedCandidate(candidate, usedIds))",
        "renderGamePlugins",
        "renderCustomGames",
        "refreshGameWindows",
        "renderDetectedGames",
        "showDetectedGamesDialog",
        "addSelectedDetectedGames",
        "$(\"add-custom-game\").addEventListener(\"click\", showGameWindowPicker)",
        "$(\"detect-games\").addEventListener(\"click\", showDetectedGamesDialog)",
        "$(\"add-detected-games\").addEventListener(\"click\", addSelectedDetectedGames)",
        "$(\"cancel-detected-games\").addEventListener(\"click\", hideDetectedGamesDialog)",
        "$(\"refresh-game-windows\").addEventListener(\"click\", refreshGameWindows)",
        "$(\"cancel-game-picker\").addEventListener(\"click\", hideGameWindowPicker)",
    ] {
        assert!(
            js.contains(required),
            "main/settings JS must wire detected games workflow through {required}"
        );
    }
    for function in [
        "refreshGameWindows",
        "showDetectedGamesDialog",
        "addCustomGameFromWindow",
    ] {
        let body = js_function_body(&js, function);
        assert!(
            body.contains("captureForegroundWork()")
                && body.contains("isForegroundWorkCurrent(lifecycleWork)"),
            "{function} must reject a completion from before a background transition"
        );
    }
    let manual_add = js_function_body(&js, "addCustomGameFromWindow");
    assert!(
        js.contains("function customGameMatchKey")
            && manual_add.contains("customGameRuleMatchesCandidate")
            && manual_add.contains("game is already added"),
        "manual game selection must reject an exact custom-game rule already present"
    );
    let background_settings = js_function_body(&js, "releaseBackgroundSettingsUi");
    for required in [
        "gameWindowsScanId += 1;",
        "gameWindows = [];",
        "detectedGamesScanId += 1;",
        "detectedGameCandidates = [];",
        "selectedDetectedGameIds = new Set();",
    ] {
        assert!(
            background_settings.contains(required),
            "background settings teardown must invalidate and clear `{required}`"
        );
    }

    for required in ["fn detect_installed_games", "detect_installed_games,"] {
        assert!(
            app_rs().contains(required),
            "native command registry must expose detected game scan through {required}"
        );
    }

    for required in [
        ".detected-game,",
        "#detected-games-dialog,",
        "#game-window-picker-dialog",
    ] {
        assert!(
            styles_css().contains(required),
            "styles.css must style detected games workflow through {required}"
        );
    }
}

#[test]
fn steam_launch_detection_wires_settings_checkbox_and_prompt() {
    let html = index_html();
    for required in [
        "id=\"set-games-auto-detect-steam\"",
        "data-settings-key=\"games.auto_detect_steam_launches\"",
    ] {
        assert!(
            html.contains(required),
            "games settings are missing required control {required}"
        );
    }

    let settings = read_ui_js("settings.js");
    assert!(
        settings.contains("auto_detect_steam_launches: false"),
        "new installs record the desktop, so Steam launch detection starts off"
    );
    assert!(settings.contains("auto_detect_steam_launches: $(\"set-games-auto-detect-steam\").checked"));

    let main = main_js();
    for required in [
        "\"set-games-auto-detect-steam\"",
        // Unlisted Steam launches ask first: Add / Ignore / Never ask again.
        "listen(\"steam-game-prompt\"",
        "invoke(\"steam_game_prompt\")",
        // Stale snapshots (late events, the boot query) never win.
        "if (snapshot.revision < steamGamePromptRevision) return;",
        "listen(\"steam-game-prompt\", (event) => applySteamGamePromptSnapshot(event.payload))",
        // A failed Add/Ignore re-syncs instead of hiding a pending prompt.
        "applySteamGamePromptSnapshot(await invoke(\"steam_game_prompt\"));",
        "$(\"steam-game-prompt-error\").hidden = false;",
        "const target = { appId: prompt.appId, processId: prompt.processId };",
        "invoke(\"add_prompted_steam_game\", { target })",
        "invoke(\"ignore_prompted_steam_game\", { target, neverAskAgain })",
        "if (saved) mergeSavedCustomGame(saved);",
        "$(\"steam-game-prompt-dialog\").addEventListener(\"cancel\"",
    ] {
        assert!(
            main.contains(required),
            "game detection UI is missing required wiring {required}"
        );
    }
    for removed in ["Always add", "discovered_steam", "add_discovered_steam_game"] {
        assert!(!main.contains(removed), "main.js still references {removed}");
    }
    for required in [
        "<dialog id=\"steam-game-prompt-dialog\"",
        "id=\"steam-game-prompt-add\"",
        "id=\"steam-game-prompt-ignore\"",
        "id=\"steam-game-prompt-never\"",
        "<span>Never ask again</span>",
        "id=\"ignored-steam-games\"",
    ] {
        assert!(html.contains(required), "index.html is missing {required}");
    }
    let never = html.find("id=\"steam-game-prompt-never\"").unwrap();
    let add = html.find("id=\"steam-game-prompt-add\"").unwrap();
    assert!(never < add, "the Never ask again checkbox sits above the buttons");
    // Reloading saved custom games would discard unsaved Settings edits.
    assert!(!main.contains("refreshCustomGamesFromBackend"));
    assert!(!settings.contains("refreshCustomGamesFromBackend"));

    // A full Save and a Steam prompt Add never interleave: Save builds its custom
    // games list only after an in-flight add has merged its rule.
    for required in [
        "await queueSettingsWrite(async () => {\n        const saved = await invoke(\"add_prompted_steam_game\", { target });",
        "await queueSettingsWrite(async () => {\n      const settings = syncSettingsDraftFromForm();",
        "if (!validateReplayStorageForSave(settings.replay_storage)) return false;",
        "fillSettings(await invoke(\"save_settings\", { settings }));",
        // Turning games-only on also turns Steam launch detection on.
        "if ($(\"set-games-pause-when-empty\").checked) $(\"set-games-auto-detect-steam\").checked = true;",
    ] {
        assert!(main.contains(required), "main.js is missing {required}");
    }

    // The status and the checkbox follow the master auto-detect switch.
    let games = read_ui_js("settings-ffmpeg-games.js");
    assert!(games.contains("$(\"set-games-auto-detect-steam\").disabled = !detectionEnabled;"));
    assert!(games.contains("if (steamEnabled) waitingFor.push(\"new Steam games\");"));

    assert!(
        settings.contains("function mergeSavedCustomGame"),
        "settings.js must merge a prompted Steam game's rule without replacing the draft"
    );
    assert!(settings.contains("function applyIgnoredSteamGames"));
    assert!(games.contains("invoke(\"unignore_steam_game\", { appId: game.app_id })"));
    assert!(
        settings.contains("settingsIndicatorBaseline"),
        "settings.js must update the dirty baseline when merging custom games"
    );
}

#[test]
fn settings_html_never_repeats_an_element_id() {
    let html = index_html();
    let mut ids: Vec<&str> = Vec::new();
    let mut rest = html.as_str();
    while let Some(start) = rest.find("id=\"") {
        rest = &rest[start + 4..];
        let end = rest.find('"').expect("unterminated id attribute");
        ids.push(&rest[..end]);
        rest = &rest[end..];
    }
    assert!(!ids.is_empty(), "id scan must find elements");
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        ids.len(),
        sorted.len(),
        "duplicate element ids in index.html"
    );
}

#[test]
fn account_switch_clears_only_stale_upload_deck_status() {
    use boa_engine::{Context, Source};

    for pending in ["audio", "upload"] {
        for reject in [false, true] {
            let mut context = Context::default();
            context
                .eval(Source::from_bytes(
                    r#"
                    var nodes = new Map();
                    var document = {
                        getElementById(id) {
                            if (!nodes.has(id)) nodes.set(id, {textContent: '', removeAttribute() {}, replaceChildren() {}});
                            return nodes.get(id);
                        },
                        querySelector() { return {}; },
                    };
                    var window = {
                        __TAURI__: {
                            core: {}, event: {},
                            window: {getCurrentWindow() { return {}; }},
                        },
                        addEventListener() {}, clearTimeout() {},
                        setTimeout() { return 1; },
                    };
                    var PlayerCore = {};
                    var WindowLifecycleCore = {initialState() { return {}; }};
                    var GalleryWindowCore = {initialState() { return {}; }};
                    var GallerySearchCore = {initialQuickFilters() { return {}; }};
                    var WindowPickerCore = {initial() { return {}; }};
                    "#,
                ))
                .unwrap();
            for name in ["desktop-core.js", "cloud-core.js", "app-core.js", "feedback.js", "settings.js", "cloud.js"] {
                context
                    .eval(Source::from_bytes(&read_ui_js(name)))
                    .unwrap();
            }
            let main = read_ui_js("main.js");
            let progress = main
                .split("listen(\"cloud-upload-progress\", (e) => {")
                .nth(1)
                .unwrap()
                .split("\n});")
                .next()
                .unwrap();
            context
                .eval(Source::from_bytes(&format!(
                    r#"
                    var onProgress = e => {{{progress}}};
                    function settingsFor(user) {{
                        return {{cloud: {{host_url: 'host', connected_user_id: user,
                            credential_target: 'credential-' + user, uploads: {{}}}}}};
                    }}
                    currentSettings = settingsFor('a');
                    var backendSettings = currentSettings;
                    var settingsIndicatorBaseline = null;
                    var resolveOld, rejectOld;
                    var oldWork = new Promise((resolve, reject) => {{
                        resolveOld = resolve; rejectOld = reject;
                    }});
                    var uploadCalls = 0, completed = false, reloadCompleted = false;
                    var flushAudioSelectionSave = () =>
                        '{pending}' === 'audio' ? oldWork : Promise.resolve();
                    invoke = command => {{
                        if (command === 'get_settings') return Promise.resolve(backendSettings);
                        if (command === 'upload_clip_to_cloud') {{ uploadCalls++; return oldWork; }}
                        throw new Error('unexpected command: ' + command);
                    }};
                    fillCloudSettings = () => {{}};
                    var syncSettingsDirtyState = () => {{}};
                    var clearCloudPosterCache = () => {{}};
                    var renderClips = () => {{}};
                    var buttonUpdates = 0;
                    var syncUploadClipButton = () => {{ buttonUpdates++; }};
                    uploadClipToCloud({{path: 'a.mp4'}}, {{title: 'A'}})
                        .then(() => {{ completed = true; }});
                    "#,
                )))
                .unwrap();
            context.run_jobs().unwrap();
            context
                .eval(Source::from_bytes(
                    r#"
                    if (completed || $('deck-status').textContent !== 'Uploading to cloud…')
                        throw new Error('upload must still be pending');
                    resetCloudClipsCache();
                    if ($('deck-status').textContent !== 'Uploading to cloud…')
                        throw new Error('same-account reset cleared upload status');
                    backendSettings = settingsFor('b');
                    reloadSettings().then(() => { reloadCompleted = true; });
                    "#,
                ))
                .unwrap();
            context.run_jobs().unwrap();
            context
                .eval(Source::from_bytes(
                    r#"
                    if (!reloadCompleted || $('deck-status').textContent !== '')
                        throw new Error('account switch left A upload status on B');
                    onProgress({payload: {account_key: cloudAccountKey(),
                        local_clip_id: 'b', upload_status: 'uploading',
                        received_size_bytes: 50, file_size_bytes: 100}});
                    if ($('deck-status').textContent !== 'Cloud upload 50%' || buttonUpdates !== 1)
                        throw new Error('B progress must own the newer status');
                    resetCloudClipsCache();
                    "#,
                ))
                .unwrap();
            context
                .eval(Source::from_bytes(if reject {
                    "rejectOld(new Error('A failed'));"
                } else {
                    "resolveOld({record: {local_clip_id: 'a', upload_status: 'uploaded_private'}});"
                }))
                .unwrap();
            context.run_jobs().unwrap();
            context
                .eval(Source::from_bytes(&format!(
                    r#"
                    if (!completed || $('deck-status').textContent !== 'Cloud upload 50%'
                        || $('error').textContent || cloudSettings().uploads.a
                        || uploadCalls !== {})
                        throw new Error('old completion changed B state');
                    backendSettings = settingsFor('c');
                    reloadSettings();
                    "#,
                    usize::from(pending == "upload"),
                )))
                .unwrap();
            context.run_jobs().unwrap();
            context
                .eval(Source::from_bytes(
                    r#"
                    if ($('deck-status').textContent !== '')
                        throw new Error('account switch left B percentage status on C');
                    onProgress({payload: {account_key: cloudAccountKey(),
                        local_clip_id: 'c', upload_status: 'processing'}});
                    setDeckStatus('Creating clip…');
                    backendSettings = settingsFor('d');
                    reloadSettings();
                    "#,
                ))
                .unwrap();
            context.run_jobs().unwrap();
            context
                .eval(Source::from_bytes(
                    r#"
                    if ($('deck-status').textContent !== 'Creating clip…')
                        throw new Error('account switch cleared unrelated deck status');
                    onProgress({payload: {account_key: cloudAccountKey(),
                        local_clip_id: 'd', upload_status: 'processing'}});
                    backendSettings = {cloud: {}};
                    reloadSettings();
                    "#,
                ))
                .unwrap();
            context.run_jobs().unwrap();
            context
                .eval(Source::from_bytes(
                    "if ($('deck-status').textContent !== '') throw new Error('disconnect left processing status');",
                ))
                .unwrap();
        }
    }
}

#[test]
fn deck_status_success_toasts_auto_clear() {
    let js = main_js();

    assert!(
        js.contains("DECK_STATUS_TOAST_MS")
            && js.contains("deckStatusToastTimer")
            && js.contains(
                "function setDeckStatus(message, { transient = false, accountKey = \"\", durationMs = DECK_STATUS_TOAST_MS } = {})",
            ),
        "deck status messages should flow through a helper that can schedule transient toasts"
    );
    assert!(
        js.contains("window.setTimeout(() => {")
            && js.contains("if ($(\"deck-status\").textContent === message)"),
        "transient deck status toasts should clear themselves without erasing newer messages"
    );

    for required in [
        "setDeckStatus(\"Clip renamed\", { transient: true })",
        "setDeckStatus(PlayerCore.exportSuccessText(exportedClip.duration_s), {",
        "setDeckStatus(message, { transient: true })",
        "setDeckStatus(\"Cloud link copied\", { transient: true })",
        "setDeckStatus(\"Cloud upload ready\", { transient: true })",
    ] {
        assert!(
            js.contains(required),
            "success toast should auto-clear via `{required}`"
        );
    }

    for required in [
        "setDeckStatus(\"Switching audio tracks…\")",
        "setDeckStatus(\"Renaming clip…\")",
        "setDeckStatus(\"Creating clip…\")",
        "setDeckStatus(\"Uploading to cloud…\", { accountKey })",
        "setDeckStatus(\"Uploaded — processing\", { accountKey })",
    ] {
        assert!(
            js.contains(required),
            "progress status should stay explicit via `{required}`"
        );
    }
}

#[test]
fn ffmpeg_capability_cache_is_replaceable_after_managed_install() {
    let service = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/service/encoders.rs"),
    )
    .expect("read service/encoders.rs");
    let install =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ffmpeg_install.rs"))
            .expect("read ffmpeg_install.rs");
    assert!(
        service.contains("fn mft_capabilities_cached(")
            && service.contains("fn ffmpeg_capabilities_cached(")
            && service.contains("fn refresh_ffmpeg_encoder_capabilities(")
            && service.contains("fn ffmpeg_capability_identity("),
        "service must split process-static MFT caps from replaceable FFmpeg caps"
    );
    assert!(
        !service.contains("static CAPS: OnceLock<Vec<EncoderCapability>>"),
        "combined OnceLock encoder cache must be gone"
    );
    assert!(
        install.contains("refresh_ffmpeg_encoder_capabilities()")
            && install.contains("encoders-changed"),
        "managed ensure must refresh FFmpeg caps and notify the UI"
    );
}

#[test]
fn ffmpeg_install_commands_are_native_and_queryable() {
    let install =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ffmpeg_install.rs"))
            .expect("read ffmpeg_install.rs");
    let app = app_rs();
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ffmpeg-runtime.json"))
            .expect("read ffmpeg-runtime.json");

    for required in [
        "enum FfmpegInstallState",
        "Downloading {",
        "fn ffmpeg_runtime_status(",
        "async fn ensure_ffmpeg_runtime(",
        "fn cancel_ffmpeg_runtime_install(",
        "fn sweep_abandoned_staging(",
        "archive_size",
        "FFMPEG_INSTALL_EVENT",
    ] {
        assert!(
            install.contains(required),
            "ffmpeg_install.rs must expose `{required}`"
        );
    }
    assert!(
        manifest.contains("\"archive_size\": 61132883"),
        "committed manifest must pin exact archive_size bytes"
    );
    assert!(
        app.contains("crate::ffmpeg_install::ffmpeg_runtime_status")
            && app.contains("crate::ffmpeg_install::ensure_ffmpeg_runtime")
            && app.contains("crate::ffmpeg_install::cancel_ffmpeg_runtime_install")
            && app.contains("FfmpegInstallController::default()"),
        "app must manage install controller and expose status/ensure/cancel commands"
    );
    assert!(
        app.contains("ffmpeg_staging_startup_sweep_failed"),
        "startup must sweep abandoned ffmpeg staging"
    );
}

#[test]
fn ffmpeg_install_is_reachable_from_settings_and_blocked_library_actions() {
    let html = index_html();
    let main = main_js();
    let settings = settings_js();
    let library = library_js();
    let review = review_js();

    for required in [
        "id=\"ffmpeg-runtime-status\"",
        "id=\"ffmpeg-runtime-progress\"",
        "id=\"ffmpeg-runtime-install\"",
        "id=\"ffmpeg-runtime-cancel\"",
        "id=\"poster-runtime-install\"",
    ] {
        assert!(
            html.contains(required),
            "managed FFmpeg UI must expose `{required}`"
        );
    }
    for required in [
        "invoke(\"ffmpeg_runtime_status\")",
        "invoke(\"ensure_ffmpeg_runtime\")",
        "invoke(\"cancel_ffmpeg_runtime_install\")",
        "function applyFfmpegInstallSnapshot(",
    ] {
        assert!(
            settings.contains(required),
            "settings runtime controller must contain `{required}`"
        );
    }
    assert!(
        main.contains("listen(\"ffmpeg-install\"")
            && main.contains("listen(\"encoders-changed\"")
            && main.contains("installFfmpegForPosters"),
        "frontend must subscribe to native progress/capability refresh and wire poster install"
    );
    assert!(
        library.contains("showPosterRuntimeWarning")
            && review.contains("ffmpegRuntimeUnavailable(error)")
            && review.contains("ensureFfmpegRuntime("),
        "poster, audio-preview, and Copy Clip failures must offer install-and-retry"
    );
}

#[test]
fn signed_ffmpeg_upgrade_shows_progress_and_keeps_manual_repair_available() {
    let js = settings_js();
    let css = styles_css();
    assert!(js.contains("Updating FFmpeg"));
    assert!(js.contains("superseded_managed"));
    for id in ["ffmpeg-runtime-install", "ffmpeg-runtime-cancel", "ffmpeg-runtime-progress"] {
        assert!(css.contains(&format!("#{id}[hidden]")));
    }
    assert!(!index_html().contains("aren't code-signed"));
}

#[test]
fn windows_blocked_ffmpeg_explains_itself_without_offering_a_reinstall() {
    let html = index_html();
    let css = styles_css();
    let settings = settings_js();
    let library = library_js();
    let gallery = read_ui_js("gallery-window-core.js");
    let install =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ffmpeg_install.rs"))
            .expect("read ffmpeg_install.rs");

    for required in [
        "id=\"ffmpeg-runtime-blocked\"",
        "id=\"ffmpeg-runtime-blocked-code\"",
        "id=\"poster-runtime-warning-text\"",
        "Windows blocked FFmpeg",
        "Smart App Control",
        "App &amp; browser control",
        "CodeIntegrity",
        "3077",
    ] {
        assert!(
            html.contains(required),
            "blocked FFmpeg guidance must include `{required}`"
        );
    }
    for forbidden in ["can't be undone", "cannot be undone", "reset Windows", "reinstall Windows"] {
        assert!(
            !html.contains(forbidden),
            "blocked FFmpeg guidance must stay neutral about Smart App Control: `{forbidden}`"
        );
    }
    assert!(
        css.contains(".ffmpeg-runtime-blocked[hidden] { display: none; }"),
        "the blocked panel sets display, so it needs an explicit [hidden] rule"
    );
    assert!(
        settings.contains("snapshot.blocked")
            && settings.contains("$(\"ffmpeg-runtime-blocked\")")
            && settings.contains("install.hidden = active || managed || blocked"),
        "settings must show the blocked state and hide Install / Repair"
    );
    assert!(
        settings.contains("!snapshot.blocked"),
        "install-and-retry must not rerun work FFmpeg can't do while blocked"
    );
    assert!(
        gallery.contains("posterRuntimeBlocked")
            && library.contains("GalleryWindowCore.posterRuntimeBlocked(error)")
            && library.contains("showPosterRuntimeWarning(error, true)")
            && library.contains("install.hidden = blocked"),
        "a blocked poster runtime must explain itself without the Install FFmpeg button"
    );
    assert!(
        install.contains("EnsureAction::RefuseBlocked"),
        "ensure_ffmpeg_runtime must refuse to redownload a runtime Windows blocks"
    );
}

#[test]
fn ffmpeg_managed_runtime_verifier_is_separate_from_locate() {
    let runtime =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ffmpeg_runtime.rs"))
            .expect("read ffmpeg_runtime.rs");
    let capture = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/clipline-capture/src/ffmpeg.rs"),
    )
    .expect("read capture ffmpeg.rs");

    for required in [
        "fn verify_managed_ffmpeg_runtime(",
        "fn ffmpeg_runtime_status(",
        "struct ManagedRuntimeInfo",
        "ManagedRuntimeVerifyError",
        "fn managed_runtime_needs_repair(",
        "PROVENANCE.json",
        "manifest_sha256",
    ] {
        assert!(
            runtime.contains(required),
            "ffmpeg_runtime.rs must expose managed verifier surface `{required}`"
        );
    }
    assert!(
        capture.contains("pub fn locate()")
            && capture.contains("CLIPLINE_FFMPEG")
            && capture.contains("LOCALAPPDATA"),
        "locate() remains discovery-only and must stay in clipline-capture"
    );
    assert!(
        !capture.contains("verify_managed_ffmpeg_runtime"),
        "managed verification must not live inside locate()"
    );
}

#[test]
fn ffmpeg_capability_matrix_contracts_managed_runtime_surfaces() {
    let runtime =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ffmpeg_runtime.rs"))
            .expect("read ffmpeg_runtime.rs");
    let library = library_rs();
    let js = main_js();
    let gallery = read_ui_js("gallery-window-core.js");

    for required in [
        "enum FfmpegRequirementReason",
        "ShareableClipboardExport",
        "AudioSidecarExtract",
        "Poster",
        "SvtAv1",
        "FfmpegBackendEncoder",
        "enum FfmpegDiscoveryKind",
        "ManagedVerified",
        "ExternalUnmanaged",
        "Missing",
        "fn recording_without_ffmpeg_possible",
        "fn ffmpeg_required_for",
        "fn ensure_ffmpeg_runtime_is_noop",
        "Install the FFmpeg runtime to copy a shareable clip.",
        "Install the FFmpeg runtime to generate clip posters.",
    ] {
        assert!(
            runtime.contains(required),
            "ffmpeg_runtime.rs must expose capability-matrix surface `{required}`"
        );
    }

    assert!(
        library.contains("ffmpeg is not available for a shareable clipboard export")
            && library.contains("ffmpeg is not available for poster extraction"),
        "library paths must keep actionable missing-FFmpeg errors for share export and posters"
    );
    assert!(
        gallery.contains("posterRuntimeUnavailable")
            && gallery.contains("ffmpeg is not available for poster extraction"),
        "gallery core must recognize the poster missing-runtime error"
    );
    assert!(
        js.contains("copyClipToClipboard")
            && js.contains("copy_clip_to_clipboard"),
        "Copy Clip UI must remain the share-export entry point that will host the install affordance"
    );
    assert!(
        runtime.contains("archive_size") && runtime.contains("fn free_space_required_bytes"),
        "managed download manifest and free-space planner must carry archive_size"
    );
}

#[test]
fn clipboard_copy_distinguishes_shareable_and_original_paths() {
    let js = main_js();
    let html = index_html();
    let app = app_rs();
    let library = library_rs();

    assert!(
        library.contains("pub struct CopyClipToClipboardRequest")
            && library.contains("pub original: bool")
            && library.contains("pub struct ClipboardExportState")
            && library.contains("fn is_cancelled(&self) -> bool")
            && library.contains("request: CopyClipToClipboardRequest")
            && library.contains("window: crate::ipc::WebviewWindow")
            && library.contains(".hwnd()")
            && library.contains("window.request(\"windowHandle\", ())?")
            && library.contains(
                "copy_payload_to_clipboard(&payload, CF_HDROP as u32, owner)"
            )
            && library.contains(
                "copy_payload_to_clipboard(&payload, CF_UNICODETEXT as u32, owner)"
            ),
        "file and text copy should replace clipboard contents with their own formats",
    );
    let clipboard_command = library
        .split("pub async fn copy_clip_to_clipboard(")
        .nth(1)
        .and_then(|source| source.split("#[crate::ipc::command]").next())
        .expect("clipboard copy command");
    assert!(
        clipboard_command
            .find("let job = exports.begin();")
            .expect("start clipboard job")
            < clipboard_command
                .find("spawn_blocking")
                .expect("dispatch clipboard worker"),
        "clipboard cancellation ordering must follow the requests before workers can run"
    );
    assert!(
        app.contains("crate::library::copy_clip_to_clipboard"),
        "clipboard command should stay registered with both shells"
    );
    assert!(
        js.contains("await invoke(\"copy_clip_to_clipboard\", {")
            && js.contains("request: {")
            && js.contains("path: clip.path")
            && js.contains("audioTrackIds: original")
            && js.contains(": clipAudioTracks(clip).length")
            && js.contains("selectedAudioTrackIdsForClip(clip)"),
        "normal copy should send selected audio while original copy should bypass audio selection"
    );
    assert!(
        js.contains("async function copyClipToClipboard(event, clip = currentClip, originalOverride = null)")
            && js.contains("originalOverride ?? Boolean(event?.shiftKey)")
            && js.contains("original,")
            && js.contains("setDeckStatus(\"Preparing shareable clip…\")")
            && js.contains("setDeckStatus(message, { transient: true })")
            && js.contains("if (error === \"shareable clipboard export cancelled\")")
            && js.contains("$(\"copy-clip\").addEventListener(\"click\", (event) => activeGroup()")
            && js.contains("? copyOpenGroup(event)")
            && js.contains(": copyClipToClipboard(event)")
            && js.contains("$(\"copy-original\").addEventListener(\"click\", () => activeGroup()")
            && js.contains("? copyOpenGroup({ shiftKey: true })")
            && js.contains(": copyClipToClipboard(null, currentClip, true)"),
        "toolbar copy should adapt to long clips and quietly ignore superseded exports"
    );
    assert!(
        html.contains("id=\"clip-menu-copy\"")
            && html.contains("id=\"clip-menu-copy-shareable\"")
            && html.contains("id=\"copy-original\"")
            && html.contains("Copy original file"),
        "the explicit context actions and adaptive toolbar behavior must be discoverable"
    );
    assert!(
        app.contains(".manage(crate::library::ClipboardExportState::default())")
            && app.contains("state::<crate::library::ClipboardExportState>().cancel()")
            && library.contains("run_export_ffmpeg(&mut command, remaining, label, &is_cancelled)"),
        "closing Clipline must cancel the active backend export and its FFmpeg child"
    );
    assert!(
        library.contains("\"share-export-v3-aac-h264-cbr8m\""),
        "share export cache must not reuse Opus or default-quality transcodes"
    );
}

#[test]
fn file_rename_reapplies_selected_audio_preview() {
    let js = main_js();
    let submit = js_function_body(&js, "submitRenameFileDialog");

    assert!(
        submit.contains("requestSelectedAudioPreview();"),
        "renaming the open source file should restore the selected audio-track preview"
    );
}

#[test]
fn app_notice_toasts_auto_clear() {
    let js = main_js();

    assert!(
        js.contains("NOTICE_TOAST_MS")
            && js.contains("noticeToastTimer")
            && js.contains("function setNotice(message, { transient = false } = {})"),
        "app-wide notices should flow through a helper that can schedule transient toasts"
    );
    assert!(
        js.contains("window.setTimeout(() => {")
            && js.contains("if ($(\"notice\").textContent === message)"),
        "transient app-wide notices should clear themselves without erasing newer messages"
    );

    for required in [
        "setNotice(\"Clip renamed\", { transient: true })",
        "setNotice(\"Restored from Recycle Bin\", { transient: true })",
        "window.setTimeout(hide, 8000)",
        "setNotice(`Saved ${fmtDur(s.seconds)} ${savedKind}`, { transient: true });",
    ] {
        assert!(
            js.contains(required),
            "app-wide success notice should auto-clear via `{required}`"
        );
    }
}

#[test]
fn ui_is_split_into_markup_styles_and_logic() {
    let html = index_html();

    for asset in [
        "href=\"styles.css\"",
        "src=\"presentation-core.js\"",
        "src=\"player-core.js\"",
        "src=\"gallery-window-core.js\"",
        "src=\"gallery-search-core.js\"",
        "src=\"window-lifecycle-core.js\"",
        "src=\"app-core.js\"",
        "src=\"settings.js\"",
        "src=\"library.js\"",
        "src=\"cloud.js\"",
        "src=\"review-player.js\"",
        "src=\"first-run.js\"",
        "type=\"module\" src=\"bootstrap.mjs\"",
    ] {
        assert!(html.contains(asset), "index.html must reference {asset}");
    }

    let bootstrap = read_ui_js("bootstrap.mjs");
    assert!(
        bootstrap.contains("import { PresentationCore } from \"./presentation.mjs\"")
            && bootstrap.contains("import { PlayerCore } from \"./player-core.mjs\"")
            && bootstrap.contains("import { CloudCore } from \"./cloud-core.mjs\"")
            && bootstrap
                .contains("import { GalleryWindowCore } from \"./gallery-window-core.mjs\"")
            && bootstrap
                .contains("import { WindowLifecycleCore } from \"./window-lifecycle-core.mjs\"",)
            && bootstrap.contains("globalThis.CliplineModules = Object.freeze(")
            && bootstrap.contains("await import(\"./main.js\")"),
        "renderer startup must enter through an explicit ES-module core/controller boundary"
    );

    let gallery_core = html.find("src=\"gallery-window-core.js\"").unwrap();
    let search_core = html.find("src=\"gallery-search-core.js\"").unwrap();
    let lifecycle_core = html.find("src=\"window-lifecycle-core.js\"").unwrap();
    let app_core = html.find("src=\"app-core.js\"").unwrap();
    assert!(
        gallery_core < search_core && search_core < app_core && lifecycle_core < app_core,
        "pure gallery/search/lifecycle cores must load before controller state consumes them"
    );

    let presentation = read_ui_js("presentation-core.js");
    let library = library_js();
    let cloud = read_ui_js("cloud.js");
    let player = player_core_js();
    assert!(presentation.contains("const clipNameStem ="));
    assert!(!library.contains("function clipFileStem("));
    assert!(!cloud.contains("function clipNameStem("));
    assert!(!player.contains("const MONTHS ="));

    assert!(
        !html.contains("<style"),
        "styles belong in ui/styles.css, not inline in index.html"
    );

    for (i, chunk) in html.split("<script").skip(1).enumerate() {
        let tag_end = chunk.find('>').expect("script tag closes");
        assert!(
            chunk[..tag_end].contains("src="),
            "script tag #{i} must load an external file (logic belongs in ui/*.js modules)"
        );
        let body_end = chunk.find("</script>").expect("script element closes");
        assert!(
            chunk[tag_end + 1..body_end].trim().is_empty(),
            "script tag #{i} must not have an inline body"
        );
    }
}

#[test]
fn first_run_setup_covers_approved_defaults_and_save_flow() {
    let html = index_html();
    let css = styles_css();
    let wizard = read_ui_js("first-run.js");
    let settings = settings_js();
    let main = read_ui_js("main.js");
    let app = app_rs();

    for required in [
        "id=\"first-run-setup\"",
        "id=\"first-run-basics\"",
        "id=\"first-run-capture\"",
        "id=\"first-run-games\"",
        "id=\"first-run-review\"",
        "id=\"first-run-hotkey\" value=\"F6\"",
        "id=\"rail-hotkey\" class=\"rail-hotkey\" title=\"Save Replay: F6\">F6</div>",
        "id=\"rail-save\" title=\"Save Replay (F6)\"",
        "id=\"first-run-media-dir\" readonly",
        "id=\"first-run-quota\" type=\"number\" min=\"0\" step=\"0.5\" value=\"10\"",
        "id=\"first-run-startup\" type=\"checkbox\" checked",
        "id=\"first-run-output-enabled\" type=\"checkbox\" checked",
        "id=\"first-run-output-device\"",
        "id=\"first-run-output-volume\"",
        "id=\"first-run-mic-enabled\"",
        "id=\"first-run-mic-device\"",
        "id=\"first-run-mic-volume\"",
        "id=\"first-run-mic-mono\" type=\"checkbox\" checked",
        "id=\"first-run-test-mic\"",
        "id=\"first-run-capture-target\"",
        "id=\"first-run-pause-no-game\" type=\"checkbox\" checked",
        "id=\"first-run-replay\" type=\"range\" min=\"5\" max=\"120\" step=\"5\" value=\"30\"",
        "id=\"first-run-resolution\"",
        "<option value=\"1080p\" selected>1080p</option>",
        "id=\"first-run-quality\" type=\"range\" min=\"0\" max=\"3\" step=\"1\" value=\"1\"",
        "id=\"first-run-fps\" type=\"range\" min=\"0\" max=\"3\" step=\"1\" value=\"1\"",
        "id=\"first-run-supported-games\"",
        "id=\"first-run-detect-games\"",
        "id=\"first-run-detected-games\"",
        "id=\"first-run-summary-storage\"",
        "id=\"first-run-cancel\"",
        "id=\"first-run-finish\"",
        "id=\"first-run-error\"",
    ] {
        assert!(
            html.contains(required),
            "first-run setup must include `{required}`"
        );
    }
    assert!(!html.contains("first-run-split-output"));

    assert!(
        css.contains(".first-run-setup[hidden]")
            && css.contains(".first-run-empty-state[hidden]")
            && css.contains("display: none"),
        "first-run overlay and dynamic states need explicit hidden rules"
    );
    assert!(
        css_rule_body(&css, ".first-run-folder-control input").contains("width: 0 !important"),
        "the media-folder input must flex inside the row without pushing Browse out of bounds"
    );
    let detected_row_start = css
        .rfind(".first-run-detected-game {")
        .expect("detected-game override");
    assert!(
        css_rule_body(&css[detected_row_start..], ".first-run-detected-game {")
            .contains("grid-template-columns: auto auto minmax(0, 1fr)"),
        "detected games must align checkbox, icon, and text in that order"
    );
    for required in [
        "invoke(\"detect_installed_games\"",
        "invoke(\"save_settings\"",
        "invoke(\"set_recording\", { recording: true })",
        "customGameFromDetectedCandidate",
        "gamePluginSetting",
        "if (event.key === \"Tab\") return",
        "$(\"first-run-next\").focus()",
    ] {
        assert!(
            wizard.contains(required),
            "first-run controller must include `{required}`"
        );
    }
    assert!(
        main.contains("invoke(\"needs_first_run_setup\")")
            && main.contains("openFirstRunSetup(settings)"),
        "startup must ask the backend whether to open the setup wizard"
    );
    assert!(
        settings.contains("$(\"set-hotkey\").value || \"F6\"")
            && settings.contains("String(hotkey || \"F6\")")
            && app.contains("vec![parse_hotkey(\"F6\").unwrap()]"),
        "all startup UI and registration fallbacks must use the shipped F6 default"
    );
    assert_eq!(
        css.matches(".first-run-auto-summary {").count(),
        1,
        "recommended-summary layout and box styling belong in one CSS rule"
    );
}

#[test]
fn first_run_setup_offers_a_one_click_recommended_preset() {
    let html = index_html();
    let wizard = read_ui_js("first-run.js");

    for required in [
        "id=\"first-run-auto-setup\"",
        ">Set this up for me</button>",
        "The default microphone will be enabled when one is available.",
        "id=\"first-run-auto-summary\"",
        "id=\"first-run-auto-summary-text\"",
        "id=\"first-run-auto-warning\"",
    ] {
        assert!(
            html.contains(required),
            "recommended setup UI must include `{required}`"
        );
    }

    let helper_start = wizard
        .find("async function applyFirstRunRecommendedSetup()")
        .expect("recommended setup helper");
    let helper_end = wizard[helper_start..]
        .find("\n}\n\nfunction updateFirstRunReview")
        .map(|offset| helper_start + offset)
        .expect("recommended setup helper end");
    let helper = &wizard[helper_start..helper_end];
    for required in [
        "$(\"first-run-hotkey\").value = \"F6\"",
        "$(\"first-run-quota\").value = \"10\"",
        "$(\"first-run-startup\").checked = true",
        "$(\"first-run-output-enabled\").checked = true",
        "audioDevices.inputs.length > 0",
        "$(\"first-run-pause-no-game\").checked = true",
        "seedFirstRunRange(\"first-run-replay\", 30)",
        "$(\"first-run-resolution\").value = \"720p\"",
        "$(\"first-run-quality\").value = \"1\"",
        "$(\"first-run-fps\").value = \"1\"",
        "input.checked = true",
        "primaryDisplay()",
        "displayCaptureValue(primary)",
        "await detectFirstRunGames(true)",
        "showFirstRunStep(3)",
    ] {
        assert!(
            helper.contains(required),
            "recommended preset must include `{required}`"
        );
    }
    assert!(!wizard.contains("first-run-split-output"));
    assert!(
        !helper.contains("save_settings"),
        "recommended setup must remain a draft until Start Clipline"
    );
    assert!(
        wizard.contains("$(\"first-run-auto-setup\").addEventListener(\"click\"")
            && wizard.contains("firstRunRecommendation.warning")
            && wizard.contains("firstRunSelectedCandidateIds.size"),
        "recommended setup must be wired to Review with game and warning state"
    );
}

#[test]
fn first_run_setup_opens_on_a_full_app_welcome_choice() {
    let html = index_html();
    let css = styles_css();
    let wizard = read_ui_js("first-run.js");

    for required in [
        "id=\"first-run-intro\"",
        ">Welcome to Clipline.</h1>",
        "id=\"first-run-start-setup\"",
        ">Start setup</button>",
        "id=\"first-run-auto-setup\"",
        ">Set this up for me</button>",
    ] {
        assert!(
            html.contains(required),
            "first-run welcome screen must include `{required}`"
        );
    }
    let intro = html.find("id=\"first-run-intro\"").expect("welcome screen");
    let basics = html.find("id=\"first-run-basics\"").expect("Basics page");
    assert!(
        intro < basics,
        "welcome choices must precede the manual wizard"
    );

    assert!(
        css.contains(".first-run-setup.intro")
            && css.contains(".first-run-intro")
            && css.contains(".first-run-intro[hidden]"),
        "the welcome screen must replace the normal wizard chrome"
    );
    for required in [
        "function showFirstRunIntro()",
        "overlay.classList.add(\"intro\")",
        "$(\"first-run-intro\").hidden = false",
        "overlay.classList.remove(\"intro\")",
        "$(\"first-run-intro\").hidden = true",
        "$(\"first-run-start-setup\").addEventListener(\"click\"",
        "showFirstRunIntro();",
    ] {
        assert!(
            wizard.contains(required),
            "welcome-screen controller must include `{required}`"
        );
    }
}

#[test]
fn first_run_detected_games_use_one_step_selection() {
    let html = index_html();
    let wizard = read_ui_js("first-run.js");

    assert!(
        html.contains("id=\"first-run-select-all\" type=\"checkbox\" disabled")
            && html.contains(">Select all</span>"),
        "detected games must offer a Select all checkbox"
    );
    let select_all = html
        .find("id=\"first-run-select-all\"")
        .expect("Select all");
    let detect = html
        .find("id=\"first-run-detect-games\"")
        .expect("Detect Games");
    let detected_list = html
        .find("id=\"first-run-detected-games\"")
        .expect("detected games list");
    assert!(
        select_all < detect && detect < detected_list,
        "Select all must sit beside Detect Games above the detected list"
    );
    assert!(
        !html.contains("id=\"first-run-add-games\"")
            && !wizard.contains("$(\"first-run-add-games\")"),
        "game selection must not require a separate Add selected games action"
    );
    for required in [
        "$(\"first-run-select-all\").addEventListener(\"change\"",
        "selectAll.disabled = firstRunCandidates.length === 0",
        "selectAll.indeterminate = count > 0 && count < firstRunCandidates.length",
        "function firstRunDetectedGameAdditions()",
        "firstRunSelectedCandidateIds.add(detectedGameKey(candidate))",
        "setFirstRunBusy(true)",
        "setFirstRunBusy(false)",
    ] {
        assert!(
            wizard.contains(required),
            "one-step detected-game selection must include `{required}`"
        );
    }
    let next_handler = wizard
        .find("$(\"first-run-next\").addEventListener(\"click\"")
        .expect("Continue handler");
    let next_handler = &wizard[next_handler
        ..wizard
            .find("$(\"first-run-finish\").addEventListener")
            .expect("Finish handler")];
    assert!(
        !next_handler.contains("firstRunDetectedGameAdditions"),
        "Continue must keep detected games staged so Back can revise the selection"
    );
}

#[test]
fn recording_places_replay_storage_between_save_length_and_bitrate() {
    let html = index_html();
    let recording = html.split_once("id=\"settings-panel-recording\"").unwrap().1
        .split_once("id=\"settings-panel-storage\"").unwrap().0;
    let start = recording.find("id=\"set-replay\"").unwrap();
    let end = recording.find("id=\"set-rate-control\"").unwrap();
    let buffer = &recording[start..end];
    for control in ["set-replay-memory", "set-replay-disk-enabled", "set-replay-disk-dir",
        "choose-replay-cache-folder", "set-replay-disk-quota", "set-replay-disk-ack"] {
        assert!(buffer.contains(&format!("id=\"{control}\"")), "missing {control}");
    }
}

#[test]
fn disk_replay_save_focuses_missing_input_without_arming_discard_or_saving() {
    let mut ctx = boa_engine::Context::default();
    let main = read_ui_js("main.js");
    let save = &main[main.find("$(\"settings-save\").addEventListener").unwrap()..];
    let handler = save.split_once("video.addEventListener").unwrap().0;
    let script = [
        read_ui_js("settings.js"),
        read_ui_js("settings-capture.js"),
        r#"
        let focus, save, writes = 0, errors = 0;
        const classes = new Set();
        const fields = {};
        const $ = id => fields[id] ??= {
          classList: {remove: c => classes.delete(c), add: c => classes.add(c), toggle() {}},
          focus() { focus = id; }, scrollIntoView() {}, addEventListener(_, fn) { save = fn; }
        };
        const storage = {mode:"disk", disk_dir:" ", disk_acknowledged:false};
        syncSettingsDraftFromForm = () => ({hotkey:"F6", replay_storage:storage});
        fillSettings = () => {};
        const queueSettingsWrite = fn => fn();
        const invoke = () => ++writes;
        function clearError() {}
        function setError() { errors++; }
        function refresh() {}
        "#.to_owned(),
        handler.to_owned(),
    ].join("\n");
    ui_step(&mut ctx, &script, "true");
    let result = r#"[writes, errors, focus, classes.has("settings-shake"),
        $("settings-discard-warning").hidden, settingsDiscardWarningArmed]"#;
    assert_eq!(
        ui_step(&mut ctx, "save()", result),
        serde_json::json!([0, 0, "choose-replay-cache-folder", true, false, false])
    );
    assert_eq!(
        ui_step(&mut ctx, "storage.disk_dir = 'cache'; save()", result),
        serde_json::json!([0, 0, "set-replay-disk-ack", true, false, false])
    );
    assert_eq!(ui_step(&mut ctx, "storage.disk_acknowledged = true; save()", "writes"), 1);
    assert_eq!(ui_step(&mut ctx, "storage.mode = 'memory'; storage.disk_acknowledged = false; save()", "writes"), 2);
}

#[test]
fn replayed_first_run_setup_is_cancelable_and_preserves_hidden_settings() {
    let html = index_html();
    let wizard = read_ui_js("first-run.js");
    let main = read_ui_js("main.js");

    assert!(
        html.contains(
            "id=\"first-run-cancel\" class=\"first-run-cancel\" type=\"button\" hidden>Cancel</button>",
        )
            && html.contains("<span>Replay storage</span><strong id=\"first-run-summary-storage\""),
        "Settings replay needs an exit and must disclose recommended memory storage"
    );
    for required in [
        "openFirstRunSetup(currentSettings, true)",
        "function seedFirstRunFromSettings(settings)",
        "$(\"first-run-hotkey\").value = settings.hotkey || \"F6\"",
        "$(\"first-run-quota\").value = String(settings.disk_quota_gb ?? 10)",
        "$(\"first-run-output-enabled\").checked = !!audio.output_enabled",
        "$(\"first-run-pause-no-game\").checked = games.auto_detect && games.pause_when_no_game",
        "$(\"first-run-resolution\").value = resolution",
        "function resetFirstRunGameDetection()",
        "async function cancelFirstRunSetup()",
        "closeFirstRunSetup({ discard: true })",
        "toggleSettings(true)",
        "const shouldStartRecording = !firstRunReplay",
        "if (shouldStartRecording)",
        "firstRunCloseResolver",
        "event.key !== \"Escape\"",
    ] {
        assert!(
            wizard.contains(required),
            "safe Settings replay must include `{required}`"
        );
    }
    assert!(
        main.find("await openFirstRunSetup(settings)")
            < main.find("checkForUpdates({ manual: false })"),
        "automatic update checks must be scheduled only after first-run setup closes"
    );
    let draft = read_ui_js("first-run-settings.js");
    assert!(
        draft.contains("outputResolutionOption($(\"first-run-resolution\").value)")
            && draft.contains("settings.output_resolution = resolution.id")
            && wizard.matches("= firstRunRecordingPreset()").count() == 2,
        "Review and field syncing must use the same normalized recording preset as save"
    );
    assert!(
        wizard.contains("renderFirstRunAudioDevices(settings.audio || defaultAudioSettings())")
            && wizard.contains("staleLabel: output.label")
            && read_ui_js("first-run-settings.js").contains("selectedOptions[0]?.dataset.deviceName"),
        "replaying first-run must preserve an unavailable saved playback endpoint"
    );
}

#[test]
fn settings_general_tab_replays_first_run_setup() {
    let html = index_html();
    let wizard = read_ui_js("first-run.js");

    for required in [
        "id=\"settings-panel-general\"",
        "id=\"play-first-run-wizard\"",
        ">Play first-time wizard</button>",
    ] {
        assert!(
            html.contains(required),
            "settings wizard replay UI must include `{required}`"
        );
    }
    for required in [
        "$(\"play-first-run-wizard\").addEventListener(\"click\"",
        "settingsHaveUnsavedChanges()",
        "showSettingsDiscardWarning()",
        "toggleSettings(false)",
        "openFirstRunSetup(currentSettings, true)",
    ] {
        assert!(
            wizard.contains(required),
            "settings wizard replay action must include `{required}`"
        );
    }
    let open_start = wizard
        .find("async function openFirstRunSetup")
        .expect("first-run setup opener");
    let open_end = wizard[open_start..]
        .find("\n}\n\n$(\"play-first-run-wizard\")")
        .map(|offset| open_start + offset)
        .expect("first-run setup opener end");
    let opener = &wizard[open_start..open_end];
    for required in [
        "finish.disabled = false",
        "finish.textContent = replay ? \"Save Settings\" : \"Start Clipline\"",
        "$(\"first-run-back\").disabled = false",
        "$(\"first-run-cancel\").hidden = !replay",
        "resetFirstRunGameDetection()",
        "seedFirstRunFromSettings(settings)",
    ] {
        assert!(
            opener.contains(required),
            "reopening the wizard must reset `{required}`"
        );
    }
}

#[test]
fn recycle_refusal_offers_a_separate_permanent_delete_confirmation() {
    let review = read_ui_js("review-clips.js");
    let complete = js_function_body(&review, "completeDeletion");
    let app = app_rs();
    assert!(complete.contains("report.requires_permanent_delete"));
    assert!(complete.contains("Delete permanently"));
    assert!(review.contains("await confirmDeleteDialog(\"Delete permanently?\""));
    assert!(app.contains("crate::library::delete_clips_permanently"));
}

#[test]
fn permanent_delete_only_invokes_the_backend_after_the_second_confirmation() {
    use boa_engine::{Context, Source};

    let mut context = Context::default();
    context.eval(Source::from_bytes(r#"
        var $ = () => ({ textContent: "Delete this clip?" });
        var clipsCache = [{ path: "oversize.mp4", title: "Practice take" }];
        var PlayerCore = { sameClipPath: (left, right) => left === right };
        var events = [], action, answer;
        var clearError = () => {};
        var setError = (_, options) => { events.push(options.message); action = options.action; };
        var setNotice = () => {};
        var plural = (count, label) => `${count} ${label}`;
        var invoke = (command, args) => {
            events.push([command, args.token]);
            return Promise.resolve({ deleted: ["oversize.mp4"], failed: [] });
        };
    "#)).unwrap();
    context.eval(Source::from_bytes(&read_ui_js("review-clips.js"))).unwrap();
    context.eval(Source::from_bytes(r#"
        applyDeletion = async (paths) => { events.push(paths); clipsCache = []; };
        showRecycleUndo = (token) => events.push(token);
        confirmDeleteDialog = (title, options) => {
            events.push([title, options.permanentReason, options.clip?.title]);
            return new Promise(resolve => { answer = resolve; });
        };
        var declined = { token: "confirmed-list", clips: [["oversize.mp4", "too_large"]] };
        completeDeletion({ deleted: ["recycled.mp4"], undo_token: "undo", requires_permanent_delete: declined });
    "#)).unwrap();
    context.run_jobs().unwrap();
    context.eval(Source::from_bytes("action.run(); answer(false);\n")).unwrap();
    context.run_jobs().unwrap();
    let before = context.eval(Source::from_bytes("JSON.stringify(events)")).unwrap();
    assert_eq!(before.as_string().unwrap().to_std_string_escaped(),
        r#"[["recycled.mp4"],"undo","Windows couldn’t recycle 1 clip.",["Delete permanently?","A file is too large for the Recycle Bin.","Practice take"]]"#);

    context.eval(Source::from_bytes("action.run(); answer(true);\n")).unwrap();
    context.run_jobs().unwrap();
    let after = context.eval(Source::from_bytes("JSON.stringify(events.slice(-2))")).unwrap();
    assert_eq!(after.as_string().unwrap().to_std_string_escaped(),
        r#"[["delete_clips_permanently","confirmed-list"],["oversize.mp4"]]"#);
}

#[test]
fn gallery_supports_multi_select_bulk_actions() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();
    let library = library_rs();
    let app = app_rs();

    for required in [
        "id=\"gallery-select-toggle\"",
        ">Select multiple</button>",
        "id=\"clip-menu-select\"",
        ">Select</button>",
        "class=\"gallery-filter-row\"",
        "class=\"gallery-filter-chips\"",
        "class=\"gallery-filter-actions\"",
        "id=\"gallery-bulk-bar\"",
        "id=\"bulk-count\"",
        "id=\"bulk-select-all\"",
        ">Select page</button>",
        "id=\"bulk-clear\"",
        "id=\"bulk-delete\"",
        "id=\"confirm-title\"",
    ] {
        assert!(
            html.contains(required),
            "gallery multi-select markup must include `{required}`"
        );
    }

    let filter_chips = html
        .find("class=\"gallery-filter-chips\"")
        .expect("gallery filter chip row exists");
    let select_toggle = html
        .find("id=\"gallery-select-toggle\"")
        .expect("gallery select toggle exists");
    let bulk_bar = html
        .find("id=\"gallery-bulk-bar\"")
        .expect("gallery bulk action bar exists");
    let gallery_grid = html
        .find("id=\"gallery-grid\"")
        .expect("gallery grid exists");
    assert!(
        filter_chips < select_toggle && select_toggle < bulk_bar && bulk_bar < gallery_grid,
        "bulk action bar must live inside the filter toolbar before the grid"
    );
    assert!(
        html.find("id=\"gallery-sort\"")
            .expect("gallery sort exists")
            > filter_chips,
        "Arrange by and Sort share the filter toolbar so the header only holds search at 960px"
    );

    for required in [
        "selectedClipPaths",
        "selectMode",
        "function toggleClipSelection",
        "function selectClipFromContext",
        "function clearSelection",
        "function selectAllVisible",
        "function exitSelectMode",
        "function syncSelectionControls",
        "function syncBulkBar",
        "function applyDeletion",
        "function showRecycleUndo",
        "function confirmBulkDelete",
        "function bulkDeleteSelected",
        "const DEFAULT_DELETE_CONFIRM_TITLE",
        "dataset.clipPath",
        "selectedClipPaths.has(GalleryWindowCore.clipPathKey(c.path))",
        "Select multiple",
        "Done",
        "selectMode || count > 0",
        "await invoke(\"delete_clips\"",
        "gallerySource !== \"local\"",
        "$(\"clip-menu-select\").hidden = false",
        "$(\"clip-menu-select\").hidden = true",
        "selectClipFromContext(clip.path)",
    ] {
        assert!(
            js.contains(required),
            "main.js must wire multi-select behavior through `{required}`"
        );
    }

    assert!(
        library.contains("pub async fn delete_clips")
            && library.contains("fn recycle_clips_unlocked")
            && library.contains("fn remove_clip_files")
            && library.contains("DeletedClipsReport"),
        "library.rs must expose a shared deletion helper, batch delete command, testable core, and report struct"
    );
    assert!(
        app.contains("crate::library::delete_clips") && app.contains("crate::library::undo_delete"),
        "native command registry must register delete and undo"
    );

    for required in [
        ".gallery-bulk-bar",
        ".gallery-bulk-bar[hidden]",
        ".gallery-filter-row",
        ".gallery-filter-chips",
        ".gallery-filter-actions",
        ".gallery-grid.select-mode .card",
        ".gallery-grid.select-mode .card-fav-toggle",
        ".card.selected",
    ] {
        assert!(
            css.contains(required),
            "multi-select UI needs stable styling for `{required}`"
        );
    }
    assert!(
        !js.contains("card-check")
            && !js.contains("check.addEventListener")
            && !js.contains("bulkUploadSelected")
            && !js.contains("uploadOneClipBulk")
            && !css.contains(".card-check"),
        "multi-select mode should use whole-card selection, not a competing per-card checkbox"
    );
    assert!(
        html.contains("id=\"bulk-upload\" type=\"button\" hidden") && !html.contains("Upload to cloud"),
        "bulk upload is hidden until Clipline Cloud is connected and goes through its own confirm dialog"
    );
    assert!(
        !html.contains("id=\"bulk-cancel\"") && !js.contains("$(\"bulk-cancel\")"),
        "the active Select multiple control should be the single manual exit from select mode"
    );

    let delete_clip_fn = js
        .split("async function deleteClip")
        .nth(1)
        .and_then(|rest| rest.split("async function openFolder").next())
        .expect("deleteClip function body exists");
    assert!(
        delete_clip_fn.contains("await completeDeletion(await invoke(\"delete_clip\", { path }));"),
        "single delete should use the shared post-delete reconciliation helper"
    );

    let bulk_delete_fn = js
        .split("async function bulkDeleteSelected")
        .nth(1)
        .and_then(|rest| rest.split("/* ---- backend events ---- */").next())
        .expect("bulkDeleteSelected function body exists");
    assert!(
        bulk_delete_fn.contains("await completeDeletion(report);"),
        "bulk delete should refresh storage and close the current review through the shared helper"
    );
    let review = read_ui_js("review-clips.js");
    let complete = js_function_body(&review, "completeDeletion");
    for required in ["if (report.undo_token) showRecycleUndo", "formatDeletionFailures(report.failed)", "await applyDeletion(report.deleted);"] {
        assert!(complete.contains(required), "delete reconciliation needs {required}");
    }
    let applied = complete.find("await applyDeletion(report.deleted);").unwrap();
    assert!(applied < complete.find("showRecycleUndo(report.undo_token)").unwrap());
    assert!(applied < complete.find("setError(failures").unwrap(),
        "opening a surviving group member must happen before showing deletion failures");
    assert!(
        bulk_delete_fn.contains("if (report.deleted.length > 0) exitSelectMode();"),
        "bulk delete should leave select mode after at least one clip is removed"
    );

    let select_from_context = js_function_body(&js, "selectClipFromContext");
    assert!(
        select_from_context.contains("selectMode = true")
            && select_from_context.contains("selectedClipPaths.set(GalleryWindowCore.clipPathKey(path), path)")
            && select_from_context.contains("syncSelectionControls()"),
        "context-menu Select must turn on select multiple and select the right-clicked clip"
    );

    let select_all_fn = js
        .split("function selectAllVisible")
        .nth(1)
        .and_then(|rest| rest.split("function exitSelectMode").next())
        .expect("selectAllVisible function body exists");
    assert!(
        !select_all_fn.contains("galleryGroups(sortGalleryClips(filterGalleryClips(clipsCache)))"),
        "selectAllVisible should select from rendered card paths without re-running the gallery pipeline"
    );

    let select_toggle_handler = js
        .split("$(\"gallery-select-toggle\").addEventListener(\"click\"")
        .nth(1)
        .and_then(|rest| rest.split("$(\"bulk-select-all\")").next())
        .expect("gallery select toggle handler exists");
    assert!(
        !select_toggle_handler.contains("gallery-grid")
            && !select_toggle_handler.contains("classList.add(\"select-mode\")")
            && !select_toggle_handler.contains("classList.remove(\"select-mode\")"),
        "select-mode visual class ownership should live in the selection sync helpers"
    );

}

#[test]
fn groups_are_created_from_trim_and_managed_in_the_library() {
    let html = index_html();
    let js = main_js();
    let css = styles_css();
    let library = library_rs();
    let groups = library_groups_rs();
    let app = app_rs();
    let config: serde_json::Value =
        serde_json::from_str(&tauri_config()).expect("tauri.conf.json should parse");

    for required in [
        "id=\"add-to-group\"",
        "id=\"group-picker-dialog\"",
        "id=\"group-picker-select\"",
        "id=\"group-picker-name\"",
        "id=\"group-preload-video\"",
        "id=\"copy-clip\"",
        "id=\"upload-clip\"",
        "id=\"delete-clip\"",
        "id=\"clip-menu-remove-group\"",
    ] {
        assert!(html.contains(required), "groups markup must include `{required}`");
    }
    for required in [
        "function openGroupPicker",
        "function submitGroupPicker",
        "function libraryItemMeta",
        "function topLevelLocalClips",
        "function openGroupView",
        "function openGroupMember",
        "function renderGroupClipRail",
        "function advanceGroupPlayback",
        "function moveGroupClip",
        "function reorderGroupMembers",
        "function removeClipFromGroup",
        "function showGroupClipContextMenu",
        "function copyOpenGroup",
        "function uploadOpenGroup",
        "function deleteOpenGroup",
        "function groupCompilationClip",
        "function groupFingerprint",
        "function groupNameKey",
        "groupNameKey(clip.source_group) === groupNameKey(group.name)",
        "clip.source_group_fingerprint === fingerprint",
        "await invoke(\"reorder_group\"",
        "await invoke(\"remove_from_group\"",
        "filterGalleryClips(group.members, { groupName: group.name })",
        r#"if ($("group-picker-confirm").disabled) return;"#,
        "if (groupCompilationInflight.has(key)) return groupCompilationInflight.get(key);",
        "const compilation = groupCompilationClip(group)",
        "const record = compilation ? clipCloudRecord(compilation) : null",
        "openUploadDialog(exportedClip)",
        "copyClipToClipboard(event, exportedClip)",
        "openGroupMember(replacement)",
        "await invoke(\"delete_clips\"",
        "addEventListener(\"contextmenu\"",
        "setDeckStatusAction(\"Open group\"",
        "addEventListener(\"dragstart\"",
        "addEventListener(\"dragover\"",
        "addEventListener(\"drop\"",
        "openClip(clip, { preserveGroup: true, autoplay })",
        "video.addEventListener(\"ended\", advanceGroupPlayback)",
        "observePoster(clip.path, cell)",
        "function preloadNextGroupMember",
        "function beginGroupPlaybackBridge",
        "function finishGroupPlaybackBridge",
        "video.addEventListener(\"loadeddata\", finishGroupPlaybackBridge)",
    ] {
        assert!(js.contains(required), "groups UI must include `{required}`");
    }
    assert!(
        !html.contains("id=\"group-view-dialog\""),
        "groups must reuse the review player instead of a standalone dialog"
    );
    for removed in [
        "id=\"group-review-actions\"",
        "id=\"group-export\"",
        "id=\"group-upload\"",
    ] {
        assert!(
            !html.contains(removed),
            "group review should reuse header actions instead of `{removed}`"
        );
    }
    for required in [
        ".group-card",
        ".group-poster-mosaic",
        ".group-poster-cell",
        ".group-clip-row",
        ".group-clip-row.drag-before",
        ".group-clip-row.drag-after",
        "#group-preload-video",
    ] {
        assert!(css.contains(required), "groups styling must include `{required}`");
    }
    assert!(
        js.contains("filter((clip) => !clip.group && !current.has(clip))"),
        "only group members and the selected current compilation should be hidden"
    );
    let filter_chips = html
        .split("<div class=\"gallery-filter-chips\" role=\"group\" aria-label=\"Filter clips\">")
        .nth(1)
        .and_then(|rest| rest.split("</div>").next())
        .expect("gallery filter chips");
    let separator = filter_chips.find("class=\"g-sep\"").expect("filter separator");
    let groups_filter = filter_chips.find("data-filter=\"group\"").expect("Groups filter");
    let markers_filter = filter_chips.find("data-filter=\"marked\"").expect("Has markers filter");
    assert!(
        groups_filter < separator && separator < markers_filter,
        "Groups is a single-select kind left of the divider; Favorites/Has markers are toggles right of it"
    );
    assert!(
        !js.contains("function renderGroupCards")
            && js.contains("const items = [...filtered, ...libraryGroups]")
            && js.contains("root.appendChild(c.members ? groupCard(c) : clipCard(c))"),
        "group cards must use the ordinary Library grouping and rendering pipeline"
    );
    assert!(
        js.contains("function localGroups(clips = clipsCache)")
            && js.contains("gameNames.size === 1 ? group.members[0].game || null : { name: \"Multiple games\" }")
            && js.contains("sessions.size === 1 ? group.members[0].session || null : \"Multiple sessions\""),
        "groups need truthful homogeneous or mixed game and session classifications"
    );
    assert!(
        js.contains("c.members.reduce((sum, member) => sum + galleryClipMarkerCount(member), 0)"),
        "Most markers sorting must count markers across a group's members"
    );
    for required in [
        "group.size_mb = group.members.reduce",
        "libraryItemMeta(group.duration_s, group.size_mb, group.modified_unix)",
        "GalleryCardCore.leadLabel(c.modified_unix, titleInfo.source)",
    ] {
        assert!(
            js.contains(required),
            "Library metadata must use duration · size · modified through `{required}`"
        );
    }
    let group_open = css_rule_body(&css, ".game-event-rail ol button.group-clip-open");
    let group_poster = css_rule_body(&css, ".group-clip-poster");
    let group_body = css_rule_body(&css, ".group-clip-body");
    assert_eq!(css_decl_value(group_open, "display"), Some("flex"));
    assert_eq!(css_decl_value(group_open, "gap"), Some("10px"));
    assert_eq!(css_decl_value(group_poster, "flex"), Some("0 0 52px"));
    assert_eq!(css_decl_value(group_body, "min-width"), Some("0"));
    assert_eq!(css_decl_value(group_body, "overflow"), Some("hidden"));
    assert_eq!(
        config
            .pointer("/app/windows/0/dragDropEnabled")
            .and_then(serde_json::Value::as_bool),
        Some(false),
        "Tauri's unused native drag handler must not intercept HTML group-row drag events"
    );
    for removed in ["group-clip-controls", "group-clip-drag", "group-clip-move"] {
        assert!(
            !js.contains(removed),
            "group rows should not render the removed `{removed}` control"
        );
    }
    for removed in [
        "move_group_clip",
        "invalidatedGroupCompilations",
        "groupCompilationClips",
        "compilation_version",
    ] {
        assert!(
            !js.contains(removed),
            "groups should delete stale reorder/cache mechanism `{removed}`"
        );
    }
    for required in [
        "pub struct ClipGroup",
        "group: Option<ClipGroup>",
        "source_group_fingerprint: Option<String>",
        "recycle_clips_unlocked",
    ] {
        assert!(library.contains(required), "group backend must include `{required}`");
    }
    for required in [
        "pub async fn export_group",
        "pub async fn reorder_group",
        "pub async fn remove_from_group",
        "remove_group_compilations_unlocked(",
    ] {
        assert!(groups.contains(required), "group commands must include `{required}`");
    }
    for required in [
        "crate::library::groups::export_group",
        "crate::library::groups::reorder_group",
        "crate::library::groups::remove_from_group",
    ] {
        assert!(app.contains(required), "command registry must include `{required}`");
    }
    assert!(
        !js_function_body(&js, "renderClips").contains("renderGroupClipRail"),
        "gallery rendering must not own review-player rail rendering"
    );
    assert!(library.contains("active_upload_source_error(clip)"));
    assert!(library.contains("append_recycle_paths(&target, &mut paths)")
        && library.contains("recycle_one_clip(bin, path, compilation, report, &mut refused)")
        && library.contains("recycle_files(bin, paths)"));
    assert!(
        js.contains("document.addEventListener(\"dragover\", preventExternalFileDrop)")
            && js.contains("document.addEventListener(\"drop\", preventExternalFileDrop)")
            && js_function_body(&js, "preventExternalFileDrop").contains("event.preventDefault();"),
        "external file drags must never navigate the WebView away from Clipline"
    );
    let export_clip_file = library
        .split("fn export_clip_file")
        .nth(1)
        .and_then(|rest| rest.split("fn export_markers_for_range").next())
        .expect("export_clip_file body");
    assert!(
        export_clip_file.contains("write_clip_metadata(")
            && !export_clip_file.contains("if group.is_some() {"),
        "all authored trim exports must carry ownership metadata"
    );
    assert!(
        js_function_body(&js, "eventRailPolicy").contains("activeGroupName")
            && js_function_body(&js, "playRailPolicy").contains("activeGroupName")
            && js_function_body(&js, "metadataPanelPolicy").contains("activeGroupName"),
        "group chrome belongs in the existing review policy layer"
    );
    let compilation = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/library/compilation.rs"),
    )
    .expect("read src/library/compilation.rs");
    let compilation_runner = compilation
        .split("fn run_compilation_ffmpeg")
        .nth(1)
        .and_then(|rest| rest.split("fn ffmpeg_compilation_args").next())
        .expect("group compilation runner");
    assert!(
        compilation_runner.contains("run_ffmpeg_fallback")
            && compilation_runner.contains("share_export_timeout_for_duration")
            && compilation_runner.contains("job.is_cancelled()")
            && !compilation_runner.contains("|| false"),
        "group compilation must reuse the shared deadline and cancellation-aware FFmpeg fallback"
    );
    assert!(
        !groups.contains("fn available_h264_encoders"),
        "H.264 encoder discovery must stay shared with normal exports"
    );
    let journal_writer = groups
        .split("fn write_group_order_journal")
        .nth(1)
        .and_then(|rest| rest.split("fn recover_group_order_transaction_unlocked").next())
        .expect("group order journal writer");
    let metadata_writer = library
        .split("fn write_clip_metadata")
        .nth(1)
        .and_then(|rest| rest.split("fn replace_clip_metadata").next())
        .expect("clip metadata writer");
    for (writer, publish) in [
        (journal_writer, "crate::windows::replace_file(&tmp, &target)"),
        (metadata_writer, "replace_clip_metadata(&tmp, &target)"),
    ] {
        assert!(
            writer.find(".sync_all()").expect("flush staging file")
                < writer.find(publish).expect("publish staging file"),
            "the staged sidecar must be flushed before publication"
        );
    }
    assert!(
        groups.contains("GROUP_ORDER_JOURNAL_FILE")
            && groups.contains("GROUP_ORDER_COMMITTED_FILE")
            && groups.contains("recover_group_order_transaction_unlocked")
            && groups.contains("let _guard = crate::gc::lock_clip_mutations();")
            && library.contains("groups::recover_group_order_transaction_unlocked(&dir)?;")
            && library.contains("crate::windows::replace_file(tmp, target)"),
        "the journal transaction must share the app-wide clip mutation lock and flush before discard"
    );
}

#[test]
fn returning_to_no_preview_selection_clears_stale_audio_status() {
    // Every applied selection (muted, direct, the playing set, a promotion) reports
    // `selectionApplied`, which updates the key and then retires the stale
    // "switching audio tracks" notice (the Audio tracks control already shows the selection).
    let review = review_js();
    let applied = js_function_body(&review, "handleReviewAudioSelectionApplied");
    let key_assign = applied.find("currentReviewAudioKey = report.selectionKey;").expect("key updated");
    let status = applied
        .find("setDeckStatus(\"\")")
        .expect("switching notice retired");
    assert!(key_assign < status, "the notice is retired against the new selection");
    assert!(
        applied.contains("=== \"Switching audio tracks…\"")
            && !applied.contains("audioSelectionLabel"),
        "only the switching notice is cleared; the selection is not repeated as a status"
    );
    assert!(review.contains("if (command.kind === \"selectionApplied\") handleReviewAudioSelectionApplied(command);"));
}

#[test]
fn gallery_card_hover_keeps_hit_target_stable() {
    let css = styles_css();
    let card_rule = css_rule_body(&css, ".card");
    let hover_rule = css_rule_body(&css, ".card:hover");
    let play_rule = css_rule_body(&css, ".card-play");
    let play_hover_rule = css_rule_body(&css, ".card:hover .card-play");
    let star_rule = css_rule_body(&css, ".card-fav-toggle");
    let star_hover_rule = css_rule_body(&css, ".card:hover .card-fav-toggle, .card:focus-within .card-fav-toggle");

    assert_eq!(
        css_decl_value(hover_rule, "transform"),
        None,
        "gallery card hover must not move the card hit target; moving it can make hover/click oscillate at card edges"
    );
    assert!(
        !css_decl_value(card_rule, "transition")
            .unwrap_or_default()
            .split(',')
            .any(|part| part.trim_start().starts_with("transform")),
        "gallery cards should not transition their own transform because hover feedback must keep the hit target stable"
    );
    assert_eq!(
        css_decl_value(play_rule, "pointer-events"),
        Some("none"),
        "the decorative play overlay must not take hover/click hit testing from the card"
    );
    assert!(
        !css_decl_value(play_rule, "transition")
            .unwrap_or_default()
            .split(',')
            .any(|part| part.trim_start().starts_with("transform"))
            && css_decl_value(play_hover_rule, "transform").is_none(),
        "the full-size play overlay should not transform on hover because it participates in thumbnail hit testing"
    );
    assert_eq!(
        css_decl_value(star_rule, "pointer-events"),
        Some("none"),
        "the invisible favorite star should not be hit-testable before the card hover makes it visible"
    );
    assert_eq!(
        css_decl_value(star_hover_rule, "pointer-events"),
        Some("auto"),
        "the favorite star should become clickable only while visible on card hover"
    );
}

#[test]
fn player_shortcuts_defer_to_any_open_dialog() {
    let main = read_ui_js("main.js");
    let handler = main
        .split("document.addEventListener(\"keydown\", (ev) => {")
        .nth(1)
        .and_then(|rest| {
            rest.split("if (ev.code === \"Escape\" && settingsOpen)")
                .next()
        })
        .expect("global keydown handler has a dialog guard");

    assert!(
        handler.contains("document.querySelector(\"dialog[open]\")"),
        "the global keydown guard must automatically cover every open dialog"
    );
    for dialog_id in [
        "confirm-dialog",
        "quit-dialog",
        "update-dialog",
        "elevation-dialog",
        "upload-dialog",
        "detected-games-dialog",
        "game-window-picker-dialog",
        "rename-file-dialog",
        "game-plugin-settings-dialog",
        "keys-dialog",
    ] {
        assert!(
            !handler.contains(dialog_id),
            "the dialog guard must not maintain a drifting special case for {dialog_id}"
        );
    }
}

#[test]
fn cloud_auth_refresh_preserves_the_unsaved_settings_draft() {
    let cloud = read_ui_js("cloud.js");
    let reload = js_function_body(&cloud, "reloadSettings");
    let connect = js_function_body(&cloud, "connectCloud");
    let disconnect = js_function_body(&cloud, "disconnectCloud");

    assert!(
        reload.contains("CloudCore.mergeBackendCloudSettings")
            && reload.contains("settingsDraft")
            && reload.contains("settingsIndicatorBaseline")
            && !reload.contains("fillSettings("),
        "cloud auth reload must patch backend-owned cloud state instead of repainting all settings"
    );
    for (name, body) in [("connect", connect), ("disconnect", disconnect)] {
        let snapshot = body
            .find("syncSettingsDraftFromForm({ resetDiscard: false })")
            .unwrap_or_else(|| panic!("{name} must snapshot the settings form before auth"));
        let invoke = body
            .find("await invoke(")
            .unwrap_or_else(|| panic!("{name} must invoke its backend command"));
        assert!(
            snapshot < invoke,
            "{name} must preserve edits before awaiting auth"
        );
    }
}

#[test]
fn cloud_byte_progress_does_not_unconditionally_rebuild_the_gallery() {
    let main = read_ui_js("main.js");
    let handler = main
        .split("listen(\"cloud-upload-progress\", (e) => {")
        .nth(1)
        .and_then(|rest| rest.split("\n});").next())
        .expect("cloud upload progress handler");

    assert!(
        handler.contains("const update = upsertCloudProgress(progress)")
            && handler.replace('\r', "").contains("if (update.renderRequired) {\n    renderClips()"),
        "gallery rebuilding must be conditional on meaningful upload-record transitions"
    );
    let condition = handler
        .find("if (update.renderRequired) {")
        .expect("conditional gallery render");
    let percentage = handler
        .find("received_size_bytes")
        .expect("live byte progress");
    assert!(
        percentage < condition,
        "the constant-size percentage update must remain live for byte-only progress"
    );
    assert_eq!(
        handler.matches("renderClips()").count(),
        1,
        "the progress handler must not keep an unconditional gallery rebuild"
    );
}

#[test]
fn support_reports_require_preview_before_private_submission() {
    let html = index_html();
    let support = read_ui_js("support.js");
    let core = read_ui_js("support-core.js");
    let css = styles_css();

    for required in [
        "data-tab=\"support\"",
        "id=\"support-description\"",
        "id=\"support-prepare\"",
        "id=\"support-preparing\"",
        "id=\"support-preview\"",
        "id=\"support-send\"",
        "id=\"support-save-copy\"",
        "id=\"support-discard\"",
        "id=\"support-cancel\"",
        "id=\"support-copy-id\"",
        "id=\"support-diagnostics-location\"",
        "private report expires and is deleted after 30 days",
        "Recordings, clips, media filenames, screenshots, raw settings.json",
    ] {
        assert!(
            html.contains(required),
            "Support UI must disclose and expose {required}"
        );
    }
    assert_eq!(
        css_decl_value(css_rule_body(&css, ".support-section"), "display"),
        Some("grid"),
        "Support content must be a real grid so its spacing applies"
    );
    for selector in [
        ".support-preparing[hidden]",
        ".support-preview[hidden]",
        ".support-progress[hidden]",
        ".support-success[hidden]",
    ] {
        assert_eq!(
            css_decl_value(css_rule_body(&css, selector), "display"),
            Some("none"),
            "{selector} must override the visible Support panel display rule"
        );
    }
    assert!(
        core.contains("globalThis.SupportCore")
            && core.contains("function transitionSupportPhase")
            && core.contains("function supportView"),
        "Support workflow visibility must come from a DOM-free phase model"
    );
    let prepare = support
        .find("invoke(\"prepare_bug_report\"")
        .expect("support preparation command");
    let submit = support
        .find("invoke(\"submit_bug_report\"")
        .expect("support submission command");
    assert!(
        prepare < submit && support.contains("Review the included file list"),
        "submission must be a distinct action after preparing and previewing the bundle"
    );
    assert!(
        support.contains("const description = $(\"support-description\").value;")
            && !support.contains("$(\"support-description\").value.trim()"),
        "the problem description must be transmitted exactly as entered"
    );
    assert!(
        support.contains("invoke(\"save_prepared_bug_report\"")
            && support.contains("invoke(\"discard_bug_report\"")
            && support.contains("invoke(\"cancel_bug_report\"")
            && support.contains("invoke(\"diagnostics_location\"")
            && support.contains("invoke(\"support_capabilities\""),
        "prepared reports must support offline save, discard, and upload cancellation"
    );
    assert!(
        support.contains("renderSupportState(")
            && support.contains("upload_available")
            && support.contains("support-description-count"),
        "Support UI must render phases centrally and disclose development upload availability"
    );
    assert!(
        main_js().contains("function syncSettingsFooterForTab")
            && main_js().contains("Save Other Changes"),
        "the Support tab must not present an irrelevant Save Settings action"
    );
}

#[test]
fn settings_tabs_and_support_phases_are_accessible() {
    let html = index_html();
    let main = main_js();
    let support = read_ui_js("support.js");

    assert!(
        html.contains(r#"id="settings-tabs" class="settings-tabs" role="tablist""#),
        "settings navigation must expose tablist semantics"
    );
    for (name, selected) in [
        ("general", "true"),
        ("capture", "false"),
        ("recording", "false"),
        ("games", "false"),
        ("storage", "false"),
        ("support", "false"),
    ] {
        assert!(
            html.contains(&format!(
                r#"id="settings-tab-{name}" class="tab{}" role="tab" aria-selected="{selected}" aria-controls="settings-panel-{name}" data-tab="{name}""#,
                if name == "general" { " active" } else { "" }
            )),
            "settings tab {name} must identify and control its panel"
        );
        let panel_id = format!(r#"id="settings-panel-{name}""#);
        let panel_start = html.find(&panel_id).expect("settings panel id");
        let panel_tag_start = html[..panel_start]
            .rfind("<div")
            .expect("settings panel tag");
        let panel_tag_end = html[panel_start..]
            .find('>')
            .map(|offset| panel_start + offset)
            .expect("settings panel tag close");
        let panel_tag = &html[panel_tag_start..=panel_tag_end];
        assert_eq!(tag_attr(panel_tag, "role"), Some("tabpanel"));
        let labelled_by = format!("settings-tab-{name}");
        assert_eq!(
            tag_attr(panel_tag, "aria-labelledby"),
            Some(labelled_by.as_str())
        );
    }
    assert!(
        main.contains(r#"setAttribute("aria-selected", String(t === tab))"#)
            && main.contains(r#"setAttribute("tabindex", t === tab ? "0" : "-1")"#),
        "tab activation must synchronize keyboard and selected state"
    );
    assert!(
        main.contains(r#"$("settings-tabs").addEventListener("keydown""#)
            && main.contains("\"ArrowLeft\"")
            && main.contains("\"ArrowRight\"")
            && main.contains("\"Home\"")
            && main.contains("\"End\"")
            && main.contains("activateSettingsTab(nextTab, { focus: true })"),
        "roving settings tabs must support the ARIA keyboard navigation pattern"
    );
    assert!(
        support.contains("focusSupportPhase")
            && support.contains(r#"target.focus({ preventScroll: true })"#),
        "Support phase changes must move focus to the newly visible result"
    );
}

#[test]
fn frontend_failures_are_forwarded_to_bounded_native_diagnostics() {
    let core = read_ui_js("app-core.js");
    assert!(
        core.contains("window.addEventListener(\"error\"")
            && core.contains("window.addEventListener(\"unhandledrejection\"")
            && core.contains("invoke(\"log_frontend_event\""),
        "global JavaScript failures must be sent to the validated native diagnostic command"
    );
}

#[test]
fn auto_delete_setting_explains_the_deletion_order_quota_gc_uses() {
    let html = index_html();
    let row = html
        .split(r#"data-settings-key="auto_delete_when_over_quota""#)
        .nth(1)
        .and_then(|rest| rest.split("</div>").next())
        .expect("auto-delete setting row");
    let gc = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gc.rs"))
        .expect("read gc.rs");

    // The copy promises this order, so it must stay the collector's order.
    for (kind, priority) in [("session", 0), ("replay", 1)] {
        assert!(
            gc.contains(&format!("\"{kind}\" => {priority},")),
            "quota GC no longer deletes {kind} clips at priority {priority}; update the setting copy"
        );
    }
    let position = |needle: &str| {
        row.find(needle)
            .unwrap_or_else(|| panic!("auto-delete description must mention {needle:?}"))
    };
    assert!(
        position("full sessions") < position("replays")
            && position("replays") < position("trims and compilations"),
        "auto-delete description must list sessions, then replays, then trims"
    );
    for promise in ["oldest first", "Favorites", "uploading"] {
        position(promise);
    }
}

#[test]
fn quota_full_is_a_durable_recording_lock_with_optional_auto_delete() {
    let html = index_html();
    let main = main_js();
    let main_file = read_ui_js("main.js");
    let app_core = read_ui_js("app-core.js");
    let settings = settings_js();

    for required in [
        r#"id="storage-quota-dialog""#,
        r#"aria-labelledby="storage-quota-title""#,
        r#"id="storage-quota-manage""#,
        r#"id="storage-quota-settings""#,
        r#"id="storage-quota-recheck""#,
        "Your clips were not deleted",
        "When auto-delete is enabled, favorited clips stay protected",
        "Clipline stops recording when this limit is reached",
        r#"id="set-auto-delete-when-over-quota""#,
        "Auto-delete oldest clips",
    ] {
        assert!(
            html.contains(required),
            "missing quota safety UI: {required}"
        );
    }
    assert!(
        main.contains(r#"listen("storage-quota-full""#)
            && main.contains(r#"listen("storage-quota-resolved""#)
            && main.contains(r#"listen("library-changed""#)
            && main.contains(r#"invoke("recheck_storage_quota", { announce: true })"#)
            && main.contains("recordingRequested = true;")
            && app_core.contains(r#"invoke("recheck_storage_quota", { announce: false })"#)
            && app_core.contains("updateStorageQuotaUsage(s);")
            && app_core.contains("function updateStorageQuotaUsage(payload)")
            && app_core.contains("function showStorageQuotaFull(payload)")
            && !main_file.contains("function updateStorageQuotaUsage(payload)")
            && !main_file.contains("function showStorageQuotaFull(payload)")
            && !main.contains("cleaned up ${s.gc_deleted}"),
        "quota handlers stay wired in main.js; the quota mutators live in app-core (global classic scope, not main.js module scope) so refreshStorage and rail controls can call them; background quota recovery must stay silent while manual checks may reopen the dialog"
    );
    assert!(
        settings.contains("blocked: \"Disk full\"")
            && settings.contains("$(\"rail-save\").disabled = storageQuotaBlocked || !recordingActive;")
            && settings.contains("showStorageQuotaFull(storageQuotaState);\n    return;"),
        "the replay control must show disk pressure and blocked actions must open quota recovery"
    );
}

#[test]
fn league_game_type_metadata_filters_the_local_library() {
    let html = index_html();
    let main = read_ui_js("main.js");
    let app_core = read_ui_js("app-core.js");
    let library = library_js();
    let search = read_ui_js("gallery-search-core.js");

    assert!(
        !html.contains(r#"id="gallery-game-type""#)
            && html.contains("id=\"gallery-search-menu\"")
            && html.contains("id=\"gallery-search-tokens\""),
        "League game type must be a search token, not a header dropdown"
    );
    assert!(
        !search.contains("const LOL_TYPE =")
            && app_core.contains("gallerySearchToken")
            && !app_core.contains("leagueGameTypePresent")
            && !library.contains("function syncLeagueGameTypeFilter")
            && !library.contains("c.game.id === \"league_of_legends\"")
            && !library.contains("Clear LoL Type filter")
            && library.contains("function syncGallerySearchFacets")
            && library.contains("GallerySearchCore.clipMatchesFacet(")
            && library.contains("GallerySearchCore.tokenIdentity(")
            && library.contains("GallerySearchCore.clipSearchHaystackExtras(")
            && main.contains("onGallerySearchInput")
            && main.contains("updateGallerySearchMenu"),
        "gallery search must use dynamic GallerySearchCore facets with zero hardcoded League-only search branches"
    );
    assert!(
        library.contains("c.game && c.game.queue ? c.game.queue.label")
            && library.contains("c.markers && c.markers.player_summary ? c.markers.player_summary.champion_name"),
        "free-text search haystack must keep League champion and queue label alongside plugin search extras"
    );
    assert!(
        library.contains("function onGallerySearchInput")
            && library.contains("gallerySource === \"cloud\"")
            && library.contains("gallerySearch = input.value.trim().toLowerCase()"),
        "cloud library search must keep the typed query as plain text, not a facet token"
    );
    let review_clips = read_ui_js("review-clips.js");
    assert!(
        review_clips.contains("plugin_summary: exported.plugin_summary || null"),
        "freshly exported marker-inclusive trims must populate plugin_summary in clipsCache before rescan"
    );
    let css = styles_css();
    assert!(
        css.contains("max-height: min(360px, calc(100vh - 140px));")
            && css.contains("overflow-y: auto;")
            && library.contains(r#"active.scrollIntoView({ block: "nearest" })"#),
        "gallery search suggestion menu must scroll vertically within viewport bounds and keep keyboard-highlighted options in view"
    );
}

#[test]
fn favorites_are_guarded_across_review_gallery_and_context_menu() {
    let html = index_html();
    let library = library_js();
    let review = review_js();
    let main = read_ui_js("main.js");

    assert!(
        html.contains(r#"id="favorite-clip""#)
            && html.contains(r#"data-filter="favorite""#)
            && html.contains(r#"id="clip-menu-favorite""#),
        "review header, filter row, and local context menu must each expose favorites"
    );
    assert!(
        review.contains(r#""favorite-clip""#)
            && review.contains("function syncFavoriteButton")
            && review.contains("aria-pressed")
            && review.contains("Remove from favorites")
            && review.contains("Add to favorites")
            && review.contains(r#"invoke("set_clip_favorite""#)
            && review.contains("replaceClipInCache"),
        "review must hide the favorite button for cloud-only clips, reflect the flag, and patch the cache after toggling"
    );
    assert!(
        library.contains("GallerySearchCore.clipPassesQuickFilters(c, galleryFilters")
            && library.contains("card-fav-toggle")
            && library.contains("toggleClipFavorite(c)")
            && library.contains("clip.favorite ? \"Remove from favorites\" : \"Add to favorites\""),
        "the gallery filter, inline card star toggle, and context-menu label must key on the favorite flag"
    );
    assert!(
        library.contains("$(\"clip-menu-favorite\").hidden = true")
            && main.contains("clip-menu-favorite"),
        "cloud/game-play menus must hide the favorite action; main.js must wire the toggle"
    );
}

#[test]
fn rail_shows_the_build_version_with_a_nightly_moon_above_the_profile() {
    let html = index_html();
    let build = html.find("id=\"rail-build\"").expect("rail build badge");
    let profile = html.find("id=\"rail-profile\"").expect("rail profile");
    assert!(build < profile, "the build badge sits above the profile icon");
    assert!(html.contains("id=\"rail-build-nightly\""));
    assert!(html.contains("id=\"rail-build-version\""));

    let main = main_js();
    for required in [
        "applyBuildInfo(response && response.build);",
        "$(\"rail-build-version\").textContent = \"v\" + build.version;",
        "$(\"rail-build-nightly\").toggleAttribute(\"hidden\", !build.nightly);",
    ] {
        assert!(main.contains(required), "main.js is missing {required}");
    }
}

// --- Review audio output: single writer and phased executor (#110, Slice 0) ---

/// Every assignment of `.muted` (excluding comparisons) in a script.
fn muted_assignments(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (index, _) in source.match_indices(".muted") {
        let rest = source[index + ".muted".len()..].trim_start();
        if rest.starts_with('=') && !rest.starts_with("==") {
            let line_start = source[..index].rfind('\n').map_or(0, |i| i + 1);
            let line_end = source[index..].find('\n').map_or(source.len(), |i| index + i);
            found.push(source[line_start..line_end].trim().to_string());
        }
    }
    found
}

#[test]
fn review_audio_output_is_the_only_writer_of_muted() {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut offenders = Vec::new();
    for entry in fs::read_dir(&ui).expect("read ui/") {
        let path = entry.expect("ui entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if !(name.ends_with(".js") || name.ends_with(".mjs")) || name == "review-audio-output.js" {
            continue;
        }
        let source = fs::read_to_string(&path).expect("read script");
        for line in muted_assignments(&source) {
            offenders.push(format!("{name}: {line}"));
        }
    }
    assert!(
        offenders.is_empty(),
        "only review-audio-output.js may write `.muted`; found:\n{}",
        offenders.join("\n")
    );

    let writer = read_ui_js("review-audio-output.js");
    let write_fn = js_function_body(&writer, "writeReviewAudioMuted");
    let create_fn = js_function_body(&writer, "createReviewAudioElement");
    assert_eq!(
        muted_assignments(&writer).len(),
        2,
        "the writer has exactly two `.muted` writes: the audited write and the silent creation"
    );
    assert_eq!(muted_assignments(write_fn).len(), 1, "writeReviewAudioMuted writes `.muted` once");
    assert_eq!(muted_assignments(create_fn).len(), 1, "createReviewAudioElement writes `.muted` once");
    // A new element is silent before it gets a source.
    let muted_at = create_fn.find(".muted = true").expect("new elements start muted");
    let src_at = create_fn.find(".src =").expect("new elements get a source");
    assert!(muted_at < src_at, "a sidecar must be muted before its source is assigned");
}

#[test]
fn review_audio_executor_mutes_then_runs_commands_then_unmutes_without_awaiting() {
    let writer = read_ui_js("review-audio-output.js");
    assert!(
        !writer.contains("async function dispatchReviewAudioOutput"),
        "the executor must be synchronous"
    );
    let dispatch = js_function_body(&writer, "dispatchReviewAudioOutput");
    assert!(!dispatch.contains("await"), "the executor must not await");
    assert!(
        dispatch.contains("reviewAudioDispatching") && dispatch.contains("reviewAudioDispatchQueue"),
        "re-entrant dispatches are queued, not applied mid-transition"
    );
    let body = js_function_body(&writer, "applyReviewAudioTransition");
    assert!(!body.contains("await"), "a transition must not await between phases");
    let reduce = body.find("PlayerCore.audioOutputReduce(").expect("the executor reduces");
    let mute = body.find("applyReviewAudioOutputPhase(map, \"mute\"").expect("mute phase");
    let commands = body.find("runReviewAudioOutputCommands(").expect("command phase");
    let unmute = body.find("applyReviewAudioOutputPhase(map, \"unmute\"").expect("unmute phase");
    assert!(
        reduce < mute && mute < commands && commands < unmute,
        "transitions apply in order: reduce, mute, commands, unmute"
    );
    let commands_fn = js_function_body(&writer, "runReviewAudioOutputCommands");
    assert!(!commands_fn.contains("await"), "commands run synchronously");
    let player = read_ui_js("review-player.js");
    assert!(player.contains("dispatchReviewAudioOutput("), "the review player routes sidecar output through the executor");
    assert!(!player.contains("createReviewAudioElement("), "elements are created only on the reducer's `create`");
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    for entry in fs::read_dir(&ui).expect("read ui/") {
        let path = entry.expect("ui entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if !(name.ends_with(".js") || name.ends_with(".mjs")) || name == "review-audio-output.js" {
            continue;
        }
        let source = fs::read_to_string(&path).expect("read script");
        assert!(!source.contains("new Audio("), "{name} creates an audio element; only the writer may");
    }
}

#[test]
fn glows_and_meters_avoid_per_frame_layout_and_paint() {
    let css = styles_css();
    assert_eq!(css_decl_value(css_rule_body(&css, ":root"), "--danger"), Some("var(--rec)"));
    assert_eq!(css_decl_value(css_rule_body(&css, ".error-text"), "color"), Some("var(--rec)"));
    assert_eq!(
        css_decl_value(css_rule_body(&css, ".rail-game.active"), "isolation"),
        Some("isolate"),
        "the glow needs its own tile stacking context"
    );
    assert_eq!(
        css_decl_value(css_rule_body(&css, ".rail-game.active::before"), "z-index"),
        Some("-1"),
        "the glow must paint behind the icon"
    );
    for (selector, animation, paint) in [
        (".rail-game.active::before", "rail-glow-pulse", "filter:"),
        ("button.primary.settings-save-glow::after", "settings-save-glow", "box-shadow:"),
    ] {
        assert!(css_rule_body(&css, selector).contains(animation));
        let frames = css_rule_body(&css, &format!("@keyframes {animation}"));
        assert!(frames.contains("opacity:") && !frames.contains(paint));
    }
    let card = css_rule_body(&css, ".card");
    assert_eq!(css_decl_value(card, "contain"), Some("layout paint style"));
    assert_eq!(css_decl_value(card, "content-visibility"), Some("auto"));
    assert!(css_decl_value(card, "contain-intrinsic-size").is_some());
    assert!(!card.contains("box-shadow"));
    assert!(css_rule_body(&css, ".card::after").contains("transition: opacity"));
    assert!(!css.contains("*::-webkit-scrollbar"));
    assert!(!css_rule_body(&css, ".setting-changed").contains("margin-inline"));
    for selector in ["#mic-meter-fill", ".first-run-mic-meter span"] {
        let rule = css_rule_body(&css, selector);
        assert_eq!(css_decl_value(rule, "transform-origin"), Some("left"));
        assert!(rule.contains("transform: scaleX(") && rule.contains("transition: transform"));
    }
    for selector in [
        ".hotkey-recorder input",
        ".hotkey-recorder .hint[data-state=\"ready\"]",
        ".hotkey-recorder .hint[data-state=\"error\"]",
    ] {
        assert!(css.contains(selector), "missing shared hotkey style {selector}");
    }
}

#[test]
fn gallery_work_stays_bounded_and_separate_from_group_review() {
    let library = library_js();
    let review = review_js();
    let render = js_function_body(&library, "renderClips");
    let views = render.find("updateViews();").expect("synchronize views first");
    let hidden = render.find("$(\"gallery-view\").hidden").expect("skip hidden gallery");
    assert!(views < hidden && hidden < render.find("beginBoundedGalleryRender()").unwrap());
    assert_eq!(render.matches("localGroups()").count(), 1);
    assert!(js_function_body(&library, "renderGroupClipRail").contains("resetGroupRailPosters()"));
    assert!(js_function_body(&library, "renderGroupClipRail").contains("observeGroupRailPoster(clip.path, poster)"));
    assert!(!js_function_body(&library, "beginBoundedGalleryRender").contains("resetGroupRailPosters"));
    for name in ["closeReview", "suspendReviewPlayback"] {
        let body = js_function_body(&review, name);
        assert!(body.contains("resetGroupRailPosters()") && body.contains("closeGroupPicker()"), "{name}");
    }
    assert!(js_function_body(&review, "openClip").contains("closeGroupPicker()"));
    assert!(js_function_body(&library, "onGallerySearchInput").contains("scheduleGallerySearchRender()"));
    assert!(js_function_body(&library, "sortGalleryClips").contains("new Map("));
    assert!(js_function_body(&library, "loadCardPoster").contains("localPosterInflight"));
    assert!(js_function_body(&library, "showGroupClipContextMenu").contains("$(\"clip-menu-favorite\").hidden = true;"));
}

#[test]
fn settings_sync_and_region_drag_keep_expensive_work_off_hot_events() {
    let settings = settings_js();
    let main = read_ui_js("main.js");
    let review = review_js();
    let toggle = js_function_body(&review, "toggleSettings");
    assert!(toggle.contains("micTestRunning") && toggle.contains("stopMicTest()"));
    assert!(toggle.contains("if (settingsHaveUnsavedChanges()) fillSettings("));
    assert!(js_function_body(&settings, "settingsHaveUnsavedChanges").contains("flushSettingsDraftSync()"));
    assert!(js_function_body(&settings, "stripEphemeralSettingsState").contains("ignored_steam_games"));
    assert!(main.contains("scheduleSettingsDraftSync()") && main.contains("closest(\"#settings-panel-support\")"));
    let move_region = js_function_body(&settings, "moveRegionDrag");
    assert!(move_region.contains("requestAnimationFrame("));
    for slow_call in ["renderRegionEditor(", "setRegion(", "syncSettingsDraftFromForm("] {
        assert!(!move_region.contains(slow_call), "region dragging must avoid {slow_call}");
    }
    assert!(js_function_body(&settings, "endRegionDrag").contains("syncSettingsDraftFromForm()"));
    assert!(js_function_body(&settings, "addCustomGameFromWindow").contains("uniqueCustomGameId(name)"));
    assert!(js_function_body(&settings, "refreshOsuApiStatus").contains("osuStatusGeneration"));
    assert!(js_function_body(&settings, "updateOsuApiSettingsFromStatus").contains("settingsIndicatorBaseline"));
    for name in ["hideGameWindowPicker", "releaseBackgroundSettingsUi"] {
        assert!(js_function_body(&settings, name).contains("gameWindowIcons.clear()"));
    }
}

#[test]
fn support_description_rendering_does_not_compare_settings() {
    let support = read_ui_js("support.js");
    let render = js_function_body(&support, "renderSupportState");
    assert!(!render.contains("settingsHaveUnsavedChanges()"));
    assert!(!render.contains("syncSettingsFooterForTab()"));
}

#[test]
fn startup_and_first_run_guard_asynchronous_ui_work() {
    let main = read_ui_js("main.js");
    let first_run = read_ui_js("first-run.js");
    let cloud = read_ui_js("cloud.js");
    let initial = js_function_body(&main, "loadInitialSettings");
    let batch = initial.find("await Promise.all(").expect("batch independent startup calls");
    assert!(batch < initial.find("isForegroundWorkCurrent(lifecycleWork)").unwrap());
    assert!(!initial.contains("renderClips()"));
    assert!(index_html().contains("id=\"first-run-hotkey\" value=\"F6\" readonly inputmode=\"none\""));
    assert!(js_function_body(&first_run, "renderFirstRunAudioDevices").contains("audio.mic_device_id"));
    assert_eq!(js_function_body(&first_run, "openFirstRunSetup").matches("seedFirstRunFromSettings(settings)").count(), 1);
    assert!(read_ui_js("app-core.js").contains("function queueSettingsWrite(write)"));
    assert!(!main.contains("function queueSettingsWrite(write)"));
    let cloud_open = js_function_body(&cloud, "openCloudEntryInApp");
    assert!(cloud_open.contains("reviewOpenGeneration") && cloud_open.contains("setNotice(\"Downloading cloud clip…\")"));
    assert!(js_function_body(&cloud, "reloadSettings").contains("settingsReloadGeneration"));
    assert!(js_function_body(&cloud, "loadCloudThumbnail").contains("makePosterImg(url,"));
    assert!(js_function_body(&main, "requestRefresh").contains("setTimeout("));
    assert!(js_function_body(&main, "syncMemoryPolling").contains("clearInterval("));
    assert!(!js_function_body(&main, "releaseBackgroundUi").contains("audioSelectionSaveErrors.clear()"));
    assert!(js_function_body(&read_ui_js("app-core.js"), "refreshMemoryUsage").contains("memoryUsageInFlight"));
    assert!(js_function_body(&review_js(), "renderVisibleSettingsSection").contains("loadSupportMetadata()"));
}

#[test]
fn review_audio_output_loads_between_player_core_and_the_review_player() {
    let html = index_html();
    let core = html.find(r#"<script src="player-core.js"></script>"#).expect("player core loads");
    let writer = html
        .find(r#"<script src="review-audio-output.js"></script>"#)
        .expect("the audio output writer loads");
    let player = html.find(r#"<script src="review-player.js"></script>"#).expect("review player loads");
    assert!(core < writer && writer < player, "player-core, then the writer, then the review player");
}

#[test]
fn replays_only_supported_games_never_offer_full_session() {
    let plugins_js = read_ui_js("settings-game-plugins.js");
    let settings_js = read_ui_js("settings.js");
    assert!(
        plugins_js.contains("plugin.replays_only")
            && plugins_js.contains("game-profile-mode-fixed"),
        "replays-only profiles must render a fixed Replays only mode instead of the Full session choice"
    );
    assert!(
        settings_js.contains("plugin && plugin.replays_only"),
        "normalizeGamePluginSettings must clamp replays-only profiles to replays_only"
    );
}

#[test]
fn game_plugin_ids_matching_the_plugin_grammar_are_kept_verbatim_in_the_ui() {
    let settings_js = read_ui_js("settings.js");
    assert!(
        settings_js.contains("/^[a-z0-9][a-z0-9_]{0,63}$/"),
        "normalizeGamePluginId must keep valid plugin ids (e.g. a__b) instead of collapsing underscores"
    );
}

#[test]
fn cs2_settings_tab_confirms_before_writing_and_offers_rebind_browse_and_restart_notice() {
    let plugins_js = read_ui_js("settings-game-plugins.js");
    let game_plugins_rs = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/game_plugins.rs"),
    )
    .expect("read src/game_plugins.rs");
    let html = index_html();
    assert!(
        game_plugins_rs.contains("const HOST_CS2_GSI_SETUP_TAB_JSON")
            && game_plugins_rs.contains(r#""id": "cs2_gsi""#)
            && game_plugins_rs.contains(r#""label": "Setup""#)
            && game_plugins_rs.contains(r#""workflow_action": "cs2_gsi_install""#)
            && game_plugins_rs.contains(r#""workflow_action": "cs2_gsi_browse_folder""#)
            && game_plugins_rs.contains("cs2_gsi_prompt_on_enable")
            && game_plugins_rs.contains("cs2_gsi_status")
            && !plugins_js.contains(r#"plugin.id === "cs2""#)
            && !plugins_js.contains(r#"plugin.id === "osu""#)
            && !plugins_js.contains(r#"plugin.id === "league_of_legends""#),
        "the CS2 Setup tab must be host-owned with zero hardcoded plugin.id switches in settings-game-plugins.js"
    );
    assert!(
        html.contains(r#"<dialog id="cs2-gsi-confirm-dialog""#)
            && html.contains(r#"id="cs2-gsi-confirm-path""#),
        "the install confirmation dialog shows the exact cfg path"
    );
    assert!(
        plugins_js.contains("function promptCs2GsiOnEnable(")
            && plugins_js.contains("plugin.presentation.on_enable_workflow")
            && plugins_js.contains("HOST_SETTINGS_WORKFLOWS[onEnableWorkflow]"),
        "enabling a plugin with on_enable_workflow triggers its scoped host workflow"
    );
    for command in [
        "cs2_gsi_status",
        "cs2_gsi_plan_install",
        "cs2_gsi_install",
        "cs2_gsi_rebind",
        "cs2_gsi_browse_folder",
        "cs2_gsi_remove_cfg",
    ] {
        assert!(plugins_js.contains(command), "CS2 workflow registry must invoke {command}");
    }
    // Install is two-phase: plan (read-only) -> confirmation -> install(confirmed).
    let plan = plugins_js.find(r#"invoke("cs2_gsi_plan_install""#).unwrap();
    let confirm = plugins_js.find("confirmCs2GsiInstall(").unwrap();
    let install = plugins_js.find(r#"invoke("cs2_gsi_install""#).unwrap();
    assert!(plan < install && confirm < install);
    assert!(plugins_js.contains("confirmed,"), "the user's answer is passed through");
    assert!(
        plugins_js.contains("restart_cs2") && plugins_js.contains("Restart Counter-Strike 2"),
        "a running CS2 gets an explicit restart notice"
    );
    assert!(
        plugins_js.contains("port_in_use") && plugins_js.contains("cs2_gsi_rebind"),
        "port conflicts surface with a one-click rebind"
    );
    assert!(
        plugins_js.contains("Show ${name} match details"),
        "generic plugins must synthesize a neutral default review toggle"
    );
    assert!(
        plugins_js.contains("Detected CS2 folder location:")
            && plugins_js.contains("detected_cs2_dirs"),
        "CS2 status provider must show the detected CS2 folder location"
    );
}

#[test]
fn plugin_status_replay_awaits_listener_before_frontend_ready_and_review_loads_detail() {
    let main = read_ui_js("main.js");
    let review = read_ui_js("review-player.js");
    let rails = read_ui_js("library-rails.js");
    let webview = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/webview.rs"),
    )
    .expect("read app/webview.rs");

    assert!(
        main.contains(r#"var pluginStatusListenerReady = listen("plugin-status""#),
        "main.js must register the plugin-status listener"
    );
    let ready_body = js_function_body(&main, "reportFrontendReady");
    let await_listeners = ready_body
        .find("pluginStatusListenerReady")
        .expect("reportFrontendReady must await pluginStatusListenerReady");
    let invoke_ready = ready_body
        .find(r#"invoke("frontend_ready")"#)
        .expect("reportFrontendReady must invoke frontend_ready");
    assert!(
        await_listeners < invoke_ready,
        "pluginStatusListenerReady must be awaited before invoking frontend_ready"
    );
    assert!(
        webview.contains(r#"app.emit("plugin-status", runtime.plugin_status_for_replay())"#),
        "frontend_ready must replay the latest revisioned plugin-status snapshot"
    );

    assert!(
        review.contains(r#"invoke("get_clip_markers""#),
        "Review open must fetch full clip markers detail via get_clip_markers"
    );
    assert!(
        rails.contains("PlayerCore.safeExternalHttpsUrl(")
            && rails.contains(r#"invoke("open_plugin_external_url""#),
        "plugin external links must validate https:// and open only on explicit click"
    );
    assert!(
        rails.contains("eventRail && eventRail.enabled && clipMatchEventMarkers(clip).length"),
        "playRailPolicy must keep .review-body single-rail when Match events is active"
    );
    let timeline = read_ui_js("review-timeline.js");
    let cards = read_ui_js("library-cards.js");
    assert!(
        timeline.contains("const HOST_GLYPH_IMAGES =")
            && timeline.contains("const HOST_GLYPH_ICONS =")
            && timeline.contains("const CATEGORY_GLYPH_FALLBACK =")
            && !timeline.contains("const MARKER_IMAGES =")
            && !timeline.contains("const MARKER_ICONS =")
            && timeline.contains("PlayerCore.pluginMarkerSublabel(m)")
            && styles_css().contains(".marker .marker-sublabel"),
        "timeline markers must resolve via host-owned glyph registry without hardcoded League MARKER_IMAGES/MARKER_ICONS tables"
    );
    assert!(
        !cards.contains("const MARKER_TICK_VARS =")
            && cards.contains("PlayerCore.markerCategoryFor(m, presentation)")
            && cards.contains("clip.plugin_summary.ticks")
            && cards.contains("PlayerCore.resolveGalleryCard("),
        "gallery cards must use resolveGalleryCard, markerCategoryFor, and bounded plugin_summary.ticks without MARKER_TICK_VARS"
    );
    assert!(
        rails.contains("if (!railVisible && !hasTimelineBlocks) return;"),
        "syncGamePlayRail must still update timelinePlayBlocks active highlight when the play rail is hidden"
    );
    let app_core = read_ui_js("app-core.js");
    let gallery = read_ui_js("library-gallery.js");
    assert!(
        app_core.contains("function clipMarkerCount(")
            && app_core.contains("clip.plugin_summary.marker_count")
            && gallery.contains("markerCount: galleryClipMarkerCount")
            && gallery.contains("galleryClipMarkerCount(member)"),
        "Library Marked filter and sort must include plugin_summary.marker_count before Review opens"
    );
    assert!(
        rails.contains("if (!clip || !gameReviewEnabledForClip(clip)) return { enabled: false };")
            && rails.contains("PlayerCore.resolveReviewRail(")
            && rails.contains("PlayerCore.resolveMetadataGroups(")
            && !rails.contains("summoner_spells")
            && !rails.contains("item_build")
            && !rails.contains("\"Rounds\"")
            && styles_css().contains("#review-side-rail[hidden]"),
        "unified review side rail and generic metadata panel must honor gameReviewEnabledForClip without hardcoded League/CS2 branches"
    );
}

#[test]
fn timeline_remote_plugin_icons_use_proxied_css_mask_with_image_probe_fallback() {
    let timeline = read_ui_js("review-timeline.js");
    assert!(
        timeline.contains("PlayerCore.isHostImageProxyUrl(")
            && timeline.contains("new Image()")
            && timeline.contains(r#"probe.crossOrigin = "anonymous""#)
            && timeline.contains("applyGlyphFallback()")
            && !timeline.contains("marker-remote-icon"),
        "proxied remote plugin marker icons must render via CSS mask-image backed by an off-DOM anonymous Image() probe with glyph fallback"
    );
}

#[test]
fn normalize_game_plugin_settings_preserves_non_empty_config_and_omits_empty() {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    let presentation_core = read_ui_js("presentation-core.js");
    let player_core = read_ui_js("player-core.js");
    let settings_js = read_ui_js("settings.js");
    ctx.eval(Source::from_bytes(presentation_core.as_bytes()))
        .expect("eval presentation-core.js");
    ctx.eval(Source::from_bytes(player_core.as_bytes()))
        .expect("eval player-core.js");
    ctx.eval(Source::from_bytes(settings_js.as_bytes()))
        .expect("eval settings.js");

    let out = ctx
        .eval(Source::from_bytes(
            br#"JSON.stringify((() => {
                const preserved = normalizeGamePluginSettings(
                    { enabled: true, recording_mode: "replays_only", config: { threshold: 3, flags: ["a"] } },
                    { id: "cs2", replays_only: true, default_enabled: false, default_recording_mode: "replays_only" }
                );
                const emptyOmitted = normalizeGamePluginSettings({ enabled: true, config: {} });
                const badOmitted = normalizeGamePluginSettings({ enabled: true, config: "bad" });
                const mapped = normalizeGamePluginSettingsMap({
                    custom_plugin: { enabled: true, config: { k: 42 } }
                });
                return {
                    preservedThreshold: preserved.config && preserved.config.threshold,
                    preservedFlags: preserved.config && preserved.config.flags,
                    hasEmptyConfig: Object.prototype.hasOwnProperty.call(emptyOmitted, "config"),
                    hasBadConfig: Object.prototype.hasOwnProperty.call(badOmitted, "config"),
                    mappedValue: mapped.custom_plugin && mapped.custom_plugin.config && mapped.custom_plugin.config.k
                };
            })())"#,
        ))
        .expect("eval settings config test")
        .as_string()
        .expect("json string")
        .to_std_string_escaped();

    assert_eq!(
        out,
        r#"{"preservedThreshold":3,"preservedFlags":["a"],"hasEmptyConfig":false,"hasBadConfig":false,"mappedValue":42}"#
    );
}

#[test]
fn declarative_settings_tabs_preserve_league_osu_cs2_and_generic_config_parity() {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    let presentation_core = read_ui_js("presentation-core.js");
    let player_core = read_ui_js("player-core.js");
    let settings_js = read_ui_js("settings.js");
    let plugins_js = read_ui_js("settings-game-plugins.js");
    let cs2_manifest = frozen_cs2_fixture_manifest();
    let host_cs2_tab = host_cs2_setup_tab_json();
    let injection_js = HOST_CS2_INJECTION_JS;
    let game_plugins_rs = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/game_plugins.rs"),
    )
    .expect("read src/game_plugins.rs");
    let league_json = game_plugins_rs
        .split("const LEAGUE_PROFILE_MANIFEST_JSON: &str = r#\"")
        .nth(1)
        .and_then(|rest| rest.split("\"#;").next())
        .expect("LEAGUE_PROFILE_MANIFEST_JSON");
    let osu_json = game_plugins_rs
        .split("const OSU_PROFILE_MANIFEST_JSON: &str = r#\"")
        .nth(1)
        .and_then(|rest| rest.split("\"#;").next())
        .expect("OSU_PROFILE_MANIFEST_JSON");

    ctx.eval(Source::from_bytes(
        br##"
        class ClassList {
            constructor() { this.set = new Set(); }
            add(...xs) { for (const x of xs) this.set.add(x); }
            remove(...xs) { for (const x of xs) this.set.delete(x); }
            toggle(x, force) {
                const on = force === undefined ? !this.set.has(x) : Boolean(force);
                if (on) this.set.add(x); else this.set.delete(x);
                return on;
            }
            contains(x) { return this.set.has(x); }
        }
        class Node {
            constructor(tag = "div") {
                this.tag = tag;
                this.children = [];
                this.dataset = {};
                this.attributes = {};
                this.listeners = {};
                this.classList = new ClassList();
                this.className = "";
                this.hidden = false;
                this.disabled = false;
                this.checked = false;
                this.value = "";
                this.placeholder = "";
                this.textContent = "";
                this.open = false;
                this.onclick = null;
            }
            append(...xs) { this.children.push(...xs); }
            appendChild(x) { this.children.push(x); return x; }
            replaceChildren(...xs) { this.children = [...xs]; }
            addEventListener(name, fn) {
                (this.listeners[name] ||= []).push(fn);
            }
            removeEventListener(name, fn) {
                if (!this.listeners[name]) return;
                this.listeners[name] = this.listeners[name].filter((f) => f !== fn);
            }
            dispatch(name, ev = {}) {
                if (name === "click" && typeof this.onclick === "function") this.onclick(ev);
                for (const fn of [...(this.listeners[name] || [])]) fn(ev);
            }
            setAttribute(k, v) { this.attributes[k] = String(v); }
            getAttribute(k) { return this.attributes[k]; }
            showModal() { this.open = true; }
            close() { this.open = false; this.dispatch("close"); }
            walk(fn) {
                fn(this);
                for (const c of this.children) if (c && typeof c.walk === "function") c.walk(fn);
            }
            querySelectorAll(sel) {
                const out = [];
                this.walk((n) => { if (matchesSelector(n, sel)) out.push(n); });
                return out;
            }
            querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
            fullText() {
                if (this.tag === "#text") return this.textContent;
                return [this.textContent, ...this.children.map((c) => c.fullText ? c.fullText() : "")].join("");
            }
        }
        function attrKeyToDataset(attr) {
            return attr.replace(/^data-/, "").replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
        }
        function matchesSelector(node, sel) {
            if (/^[a-z]+$/i.test(sel)) return node.tag === sel;
            const m = sel.match(/^\[([a-z0-9-]+)="([^"]+)"\]$/);
            if (m) {
                const key = attrKeyToDataset(m[1]);
                return String(node.dataset[key] ?? "") === m[2];
            }
            return false;
        }
        const domNodes = Object.fromEntries([
            "game-plugin-settings-dialog", "game-plugin-settings-title", "game-plugin-settings-subtitle",
            "game-plugin-settings-tabs", "game-plugin-settings-body", "supported-games", "error",
            "cs2-gsi-confirm-dialog", "cs2-gsi-confirm-path", "cs2-gsi-confirm-replace",
            "cs2-gsi-confirm-cancel", "cs2-gsi-confirm-accept"
        ].map((id) => [id, new Node(id.includes("dialog") ? "dialog" : "div")]));
        var $ = (id) => domNodes[id] || new Node();
        var window = { clearTimeout() {}, setTimeout() { return 1; } };
        var document = {
            createElement: (tag) => new Node(tag),
            createTextNode: (text) => { const n = new Node("#text"); n.textContent = text; return n; },
            querySelectorAll: (sel) => {
                const out = [];
                for (const n of Object.values(domNodes)) out.push(...n.querySelectorAll(sel));
                return out;
            },
            querySelector: (sel) => document.querySelectorAll(sel)[0] || null,
        };
        var settingsOpen = true;
        var currentClip = null;
        var clipsCache = [];
        var gamePlugins = [];
        var gamePluginSettings = {};
        var currentSettings = { games: { plugins: {} }, osu: {}, league: {} };
        var settingsDraft = { games: { plugins: {} }, osu: {}, league: {} };
        var settingsIndicatorBaseline = { games: { plugins: {} }, osu: {}, league: {} };
        var draftSyncCount = 0;
        var indicatorSyncCount = 0;
        var foregroundCurrent = true;
        var refreshCalls = 0;
        function captureForegroundWork() { return { id: 1 }; }
        function isForegroundWorkCurrent() { return foregroundCurrent; }
        function updateGameDetectionStatus() {}
        function gameIconEl() { return new Node("span"); }
        function syncSettingsChangeIndicators() { indicatorSyncCount += 1; }
        function syncSettingsDirtyState() { syncSettingsChangeIndicators(); }
        function syncSettingsDraftFromForm() { draftSyncCount += 1; syncSettingsDirtyState(); }
        function readSettings() {
            return {
                games: { plugins: JSON.parse(JSON.stringify(gamePluginSettings)) },
                osu: { ...(currentSettings.osu || {}) },
                league: { ...(leagueModeSettings || {}) }
            };
        }
        function refresh() { refreshCalls += 1; return Promise.resolve(); }
        function renderClips() {}
        function renderReviewSideRail() {}
        function renderGameMetadataPanel() {}
        function renderMarkers() {}
        function renderPlayBlocks() {}
        "##,
    ))
    .unwrap();
    ctx.eval(Source::from_bytes(presentation_core.as_bytes())).unwrap();
    ctx.eval(Source::from_bytes(player_core.as_bytes())).unwrap();
    ctx.eval(Source::from_bytes(settings_js.as_bytes())).unwrap();
    ctx.eval(Source::from_bytes(&read_ui_js("feedback.js"))).unwrap();
    ctx.eval(Source::from_bytes(plugins_js.as_bytes())).unwrap();
    ctx.eval(Source::from_bytes(
        br#"
        syncSettingsChangeIndicators = function () { indicatorSyncCount += 1; };
        syncSettingsDirtyState = function () { syncSettingsChangeIndicators(); };
        syncSettingsDraftFromForm = function () { draftSyncCount += 1; syncSettingsDirtyState(); };
        currentSettings = { games: { plugins: {} }, osu: {}, league: {} };
        settingsDraft = { games: { plugins: {} }, osu: {}, league: {} };
        settingsIndicatorBaseline = { games: { plugins: {} }, osu: {}, league: {} };
        readSettings = function () {
            return {
                games: { plugins: JSON.parse(JSON.stringify(gamePluginSettings)) },
                osu: { ...(currentSettings.osu || {}) },
                league: { ...(leagueModeSettings || {}) }
            };
        };
        "#,
    ))
    .unwrap();

    // Inject serialized real manifests for League, osu!, CS2, plus a third-party worker plugin.
    let setup_plugins = format!(
        r#"
        const leagueManifest = {league_json};
        const osuManifest = {osu_json};
        const cs2Manifest = {cs2_manifest};
        const cs2SetupTab = {host_cs2_tab};
        {injection_js}
        const leaguePlugin = {{
            id: leagueManifest.id, name: leagueManifest.name, replays_only: false,
            default_enabled: true, default_recording_mode: "full_session", event_markers: true,
            presentation: leagueManifest.presentation
        }};
        const osuPlugin = {{
            id: osuManifest.id, name: osuManifest.name, replays_only: false,
            default_enabled: true, default_recording_mode: "full_session", event_markers: false,
            presentation: osuManifest.presentation
        }};
        const cs2Plugin = {{
            id: cs2Manifest.id, name: cs2Manifest.game_name, replays_only: true,
            default_enabled: false, default_recording_mode: "replays_only", event_markers: true,
            presentation: cs2Presentation
        }};
        const thirdPartyPlugin = {{
            id: "arena_tracker", name: "Arena Tracker", replays_only: true,
            default_enabled: false, default_recording_mode: "replays_only", event_markers: true,
            presentation: {{
                settings_tabs: [{{
                    id: "options",
                    label: "Options",
                    controls: [
                        {{ type: "toggle", label: "Show clutch banner", binding: "config.show_banner", default_value: false }},
                        {{ type: "select", label: "Sensitivity", binding: "config.level", default_value: "med",
                           options: [{{ value: "low", label: "Low" }}, {{ value: "med", label: "Medium" }}, {{ value: "high", label: "High" }}] }},
                        {{ type: "text", label: "Tag", binding: "config.tag", default_value: "" }},
                        {{ type: "help_link", label: "Plugin Docs", href: "https://example.com/docs" }}
                    ]
                }}]
            }}
        }};
        gamePlugins = [leaguePlugin, osuPlugin, cs2Plugin, thirdPartyPlugin];
        ensureGamePluginDefaults();
        leagueModeSettings = defaultLeagueModeSettings();
        "#
    );
    ctx.eval(Source::from_bytes(setup_plugins.as_bytes())).unwrap();

    // Run async parity assertions across all 4 plugins.
    ctx.eval(Source::from_bytes(
        br#"
        var testReport = null;
        var invokeLog = [];
        var pendingOsuStatusResolve = null;
        var failNextOsuSave = false;
        var cs2StatusFixture = {
            port: 3001,
            port_in_use: true,
            cfg_status: "current",
            cfg_path: "C:\\CS2\\cfg\\gamestate_integration_clipline.cfg",
            detected_cs2_dirs: ["C:\\CS2"],
            detected_cfg_dirs: ["C:\\CS2\\cfg"]
        };
        var nextBrowseFolder = null;
        var nextConfirmAccept = true;

        globalThis.invoke = (cmd, args = {}) => {
            invokeLog.push([cmd, args]);
            if (cmd === "osu_api_status") {
                return new Promise((resolve) => { pendingOsuStatusResolve = resolve; });
            }
            if (cmd === "save_osu_api_settings") {
                if (failNextOsuSave) return Promise.reject("Invalid client secret");
                return Promise.resolve({
                    configured: false, secret_present: true,
                    client_id: args.request.client_id, user: args.request.user,
                    credential_target: "clipline:osu", username: null
                });
            }
            if (cmd === "test_osu_api_connection") {
                return Promise.resolve({
                    status: {
                        configured: true, secret_present: true,
                        client_id: "1234", user: "peppy",
                        credential_target: "clipline:osu", username: "peppy"
                    },
                    score_count: 12, failed_count: 2, pagination_ceiling_reached: false
                });
            }
            if (cmd === "open_osu_api_setup_guide") return Promise.resolve();
            if (cmd === "cs2_gsi_status") return Promise.resolve({ ...cs2StatusFixture });
            if (cmd === "cs2_gsi_plan_install") {
                return Promise.resolve({ cfg_path: "C:\\CS2\\cfg\\gamestate_integration_clipline.cfg", existing: "ours", expected_sha256: "reviewed" });
            }
            if (cmd === "cs2_gsi_install") {
                return Promise.resolve({ installed: Boolean(args.confirmed), restart_cs2: true });
            }
            if (cmd === "cs2_gsi_browse_folder") return Promise.resolve(nextBrowseFolder);
            if (cmd === "cs2_gsi_rebind") return Promise.resolve({ port: 3002, installed: true, restart_cs2: true });
            if (cmd === "cs2_gsi_remove_cfg") return Promise.resolve();
            if (cmd === "open_plugin_external_url") return Promise.resolve();
            return Promise.resolve();
        };

        let step = "init";
        (async () => {
            step = "league";
            // 1. League: dynamic tabs, top-level settings.league checkboxes, master toggle cascade.
            showGamePluginSettingsDialog(leaguePlugin);
            const leagueTabIds = $("game-plugin-settings-tabs").children.map((b) => b.dataset.gamePluginSettingsTab);
            const replayBox = document.querySelector('[data-league-mode-record="record_replay"]');
            replayBox.checked = false;
            replayBox.dispatch("change");
            const leagueReplayOff = leagueModeSettings.record_replay === false;

            step = "league-combo";
            if (document.querySelector('[data-league-mode-record="record_combo_inputs"]')) throw Error("combo on General");
            $("game-plugin-settings-tabs").children[3].dispatch("click");
            const recording = document.querySelector('[data-league-mode-record="record_combo_inputs"]');
            const corner = document.querySelector('[data-combo-corner="top_right"]');
            const size = document.querySelector('[data-combo-size-percent="75"]');
            const budget = document.querySelector('[data-combo-decoders="3"]');
            if (!recording.checked || !document.querySelector('[data-combo-corner="bottom_left"]').checked ||
                !document.querySelector('[data-combo-size-percent="100"]').checked ||
                !document.querySelector('[data-combo-decoders="1"]').checked) throw Error("combo defaults");
            recording.checked = false;
            recording.dispatch("change");
            corner.checked = budget.checked = size.checked = true;
            corner.dispatch("change");
            size.dispatch("change");
            budget.dispatch("change");
            $("game-plugin-settings-tabs").children[0].dispatch("click");
            $("game-plugin-settings-tabs").children[3].dispatch("click");
            if (!document.querySelector('[data-combo-corner="top_right"]').checked ||
                !document.querySelector('[data-combo-size-percent="75"]').checked || settingsDraft.league.combo_size_percent !== 75 ||
                !document.querySelector('[data-combo-decoders="3"]').checked ||
                document.querySelector('[data-league-mode-record="record_combo_inputs"]').checked ||
                settingsDraft.league.combo_decoders !== 3 || settingsDraft.league.record_replay) throw Error("combo draft");
            step = "league-match-events";
            // Click Match events tab via rendered tab button.
            $("game-plugin-settings-tabs").children[1].dispatch("click");
            const matchEventSections = $("game-plugin-settings-body").querySelectorAll("section")
                .filter((s) => s.className === "game-review-option-group")
                .map((s) => s.children[0].textContent);
            const matchGroupEnabledBox = document.querySelector('[data-review-key="enabled"]');
            matchGroupEnabledBox.checked = false;
            matchGroupEnabledBox.dispatch("change");
            const subInputsDisabled = $("game-plugin-settings-body").querySelectorAll("input")
                .filter((i) => i.dataset.reviewKey !== "enabled")
                .every((i) => i.disabled === true);

            step = "osu-open";
            // 2. osu!: Account tab, save-before-test, shared busy state, failed-save abort, generation guard, native guide.
            invokeLog = [];
            showGamePluginSettingsDialog(osuPlugin, "osu_account");
            const osuTabIds = $("game-plugin-settings-tabs").children.map((b) => b.dataset.gamePluginSettingsTab);
            const bodyInputs = $("game-plugin-settings-body").querySelectorAll("input");
            const bodyButtons = [];
            $("game-plugin-settings-body").walk((n) => { if (n.tag === "button") bodyButtons.push(n); });
            const guideBtn = bodyButtons.find((b) => b.getAttribute("aria-label") === "Open osu! API setup guide");
            const saveBtn = bodyButtons.find((b) => b.textContent === "Save");
            const testBtn = bodyButtons.find((b) => b.textContent === "Test osu! API connection");
            const hasClearButton = bodyButtons.some((b) => b.textContent.includes("Clear"));

            step = "osu-guide";
            // Trigger setup guide -> invokes native command.
            guideBtn.dispatch("click");
            await Promise.resolve();

            step = "osu-fail-save";
            // Failed save aborts test_osu_api_connection.
            bodyInputs[0].value = "1234";
            bodyInputs[1].value = "   "; // blank secret -> null
            bodyInputs[2].value = "peppy";
            failNextOsuSave = true;
            testBtn.dispatch("click");
            await Promise.resolve();
            await Promise.resolve();
            const testCalledAfterFailedSave = invokeLog.some(([c]) => c === "test_osu_api_connection");
            const blankSecretSentAsNull = invokeLog.find(([c]) => c === "save_osu_api_settings")[1].request.client_secret === null;

            step = "osu-save-test";
            // Successful save-and-test -> patches draft & baseline; stale osu_api_status cannot overwrite!
            failNextOsuSave = false;
            const staleResolve = pendingOsuStatusResolve;
            testBtn.dispatch("click");
            const bothDisabledInFlight = saveBtn.disabled === true && testBtn.disabled === true;
            for (let i = 0; i < 6; i++) await Promise.resolve();
            // Now resolve the stale status request from before save -- osuStatusGeneration must discard it.
            staleResolve({ configured: false, secret_present: false, client_id: "9999", user: "stale" });
            await Promise.resolve();
            const osuStillPeppy = currentSettings.osu.user === "peppy"
                && settingsDraft.osu.user === "peppy"
                && settingsIndicatorBaseline.osu.user === "peppy";

            step = "cs2-open";
            // 3. CS2: dynamic status predicates, two-phase confirm AND cancel, rebind, browse, enable prompt.
            invokeLog = [];
            showGamePluginSettingsDialog(cs2Plugin, "cs2_gsi");
            await Promise.resolve();
            await Promise.resolve();
            const cs2BodyText = $("game-plugin-settings-body").fullText();
            const cs2Btns = [];
            $("game-plugin-settings-body").walk((n) => { if (n.tag === "button") cs2Btns.push(n); });
            const visibleCs2Labels = cs2Btns.filter((b) => !b.hidden).map((b) => b.textContent);

            step = "cs2-confirm";
            // Click Reinstall -> confirm -> invokes cs2_gsi_install(confirmed: true) + restart notice.
            const installBtn = cs2Btns.find((b) => b.dataset.workflowControlId === "cs2_gsi_install");
            installBtn.dispatch("click");
            await Promise.resolve();
            await Promise.resolve();
            const confirmPathShown = $("cs2-gsi-confirm-path").textContent;
            $("cs2-gsi-confirm-accept").dispatch("click");
            for (let i = 0; i < 6; i++) await Promise.resolve();
            const confirmedInstallArg = invokeLog.filter(([c]) => c === "cs2_gsi_install").pop()[1];
            if (confirmedInstallArg.expectedSha256 !== "reviewed") throw new Error("missing cfg preview hash");
            const restartNoticeSet = cs2GsiNotice.includes("Restart Counter-Strike 2");

            step = "cs2-cancel";
            // Click Reinstall again -> cancel -> STILL invokes cs2_gsi_install(confirmed: false)!
            const cs2Btns2 = [];
            $("game-plugin-settings-body").walk((n) => { if (n.tag === "button") cs2Btns2.push(n); });
            const installBtn2 = cs2Btns2.find((b) => b.dataset.workflowControlId === "cs2_gsi_install");
            installBtn2.dispatch("click");
            await Promise.resolve();
            await Promise.resolve();
            $("cs2-gsi-confirm-cancel").dispatch("click");
            for (let i = 0; i < 6; i++) await Promise.resolve();
            const cancelledInstallArg = invokeLog.filter(([c]) => c === "cs2_gsi_install").pop()[1];

            // Browse cancel (null folder) does NOT plan install; Rebind invokes cs2_gsi_rebind and updates notice.
            invokeLog = [];
            nextBrowseFolder = null;
            const cs2Btns3 = [];
            $("game-plugin-settings-body").walk((n) => { if (n.tag === "button") cs2Btns3.push(n); });
            const browseBtn = cs2Btns3.find((b) => b.dataset.workflowControlId === "cs2_gsi_browse");
            browseBtn.dispatch("click");
            for (let i = 0; i < 4; i++) await Promise.resolve();
            const browseCancelPlanned = invokeLog.some(([c]) => c === "cs2_gsi_plan_install");

            const cs2Btns4 = [];
            $("game-plugin-settings-body").walk((n) => { if (n.tag === "button") cs2Btns4.push(n); });
            const rebindBtn = cs2Btns4.find((b) => b.dataset.workflowControlId === "cs2_gsi_rebind");
            rebindBtn.dispatch("click");
            for (let i = 0; i < 4; i++) await Promise.resolve();
            const rebindNoticeOk = cs2GsiNotice.includes("3002") && cs2GsiNotice.includes("Restart Counter-Strike 2");

            step = "cs2-enable";
            // Enable checkbox in Supported Games triggers on_enable_workflow (cs2_gsi_prompt_on_enable).
            invokeLog = [];
            cs2StatusFixture.cfg_status = "missing";
            cs2StatusFixture.port_in_use = false;
            cs2StatusFixture.detected_cfg_dirs = [];
            renderGamePlugins();
            const cs2EnableBox = document.querySelector('[data-game-plugin-enabled="' + cs2Manifest.id + '"]');
            cs2EnableBox.checked = true;
            cs2EnableBox.dispatch("change");
            for (let i = 0; i < 6; i++) await Promise.resolve();
            const enableOpenedCs2Setup = gamePluginSettingsDialogPluginId === cs2Manifest.id
                && gamePluginSettingsDialogTab === "cs2_gsi";

            step = "third-party";
            // 4. Third-party worker plugin: generic config.* controls + https help_link.
            invokeLog = [];
            const indicatorsBefore = indicatorSyncCount;
            showGamePluginSettingsDialog(thirdPartyPlugin, "options");
            const tpTabIds = $("game-plugin-settings-tabs").children.map((b) => b.dataset.gamePluginSettingsTab);
            const tpToggle = document.querySelector('[data-game-plugin-config-key="show_banner"]');
            tpToggle.checked = true;
            tpToggle.dispatch("change");
            const tpSelect = document.querySelector('[data-game-plugin-config-key="level"]');
            tpSelect.value = "high";
            tpSelect.dispatch("change");
            const tpText = document.querySelector('[data-game-plugin-config-key="tag"]');
            tpText.value = "clutch";
            tpText.dispatch("input");
            const tpBtns = [];
            $("game-plugin-settings-body").walk((n) => { if (n.tag === "button") tpBtns.push(n); });
            const helpBtn = tpBtns.find((b) => b.textContent === "Plugin Docs");
            helpBtn.dispatch("click");
            await Promise.resolve();

            testReport = {
                leagueTabIds,
                leagueReplayOff,
                matchEventSections,
                subInputsDisabled,
                osuTabIds,
                hasClearButton,
                testCalledAfterFailedSave,
                blankSecretSentAsNull,
                bothDisabledInFlight,
                osuStillPeppy,
                cs2HasDetectedText: cs2BodyText.includes("Detected CS2 folder location:"),
                visibleCs2Labels,
                confirmPathShown,
                confirmedInstall: confirmedInstallArg.confirmed,
                restartNoticeSet,
                cancelledInstall: cancelledInstallArg.confirmed,
                browseCancelPlanned,
                rebindNoticeOk,
                enableOpenedCs2Setup,
                tpTabIds,
                tpConfig: gamePluginSettings.arena_tracker.config,
                tpIndicatorsUpdated: indicatorSyncCount > indicatorsBefore,
                helpLinkInvoked: invokeLog.some(([c, a]) => c === "open_plugin_external_url" && a.url === "https://example.com/docs")
            };
        })().catch((err) => {
            testReport = { step, error: String(err && err.stack || err) };
        });
        "#,
    ))
    .unwrap();
    ctx.run_jobs().unwrap();

    let out = ctx
        .eval(Source::from_bytes(b"JSON.stringify(testReport)"))
        .unwrap()
        .as_string()
        .unwrap()
        .to_std_string_escaped();
    assert_eq!(
        out,
        r#"{"leagueTabIds":["general","match_events","timeline_markers","combo"],"leagueReplayOff":true,"matchEventSections":["Your events","Team fights","Map events"],"subInputsDisabled":true,"osuTabIds":["general","osu_account","osu_plays"],"hasClearButton":false,"testCalledAfterFailedSave":false,"blankSecretSentAsNull":true,"bothDisabledInFlight":true,"osuStillPeppy":true,"cs2HasDetectedText":true,"visibleCs2Labels":["Use a different port","Reinstall","Choose CS2 folder...","Remove config"],"confirmPathShown":"C:\\CS2\\cfg\\gamestate_integration_clipline.cfg","confirmedInstall":true,"restartNoticeSet":true,"cancelledInstall":false,"browseCancelPlanned":false,"rebindNoticeOk":true,"enableOpenedCs2Setup":true,"tpTabIds":["general","options"],"tpConfig":{"show_banner":true,"level":"high","tag":"clutch"},"tpIndicatorsUpdated":true,"helpLinkInvoked":true}"#
    );
}

#[test]
fn m3_dead_branch_architecture_guard() {
    let generic_renderers = [
        ("gallery-search-core.js", read_ui_js("gallery-search-core.js")),
        ("library-gallery.js", read_ui_js("library-gallery.js")),
        ("library-cards.js", read_ui_js("library-cards.js")),
        ("review-timeline.js", read_ui_js("review-timeline.js")),
        ("library-rails.js", read_ui_js("library-rails.js")),
        ("settings-game-plugins.js", read_ui_js("settings-game-plugins.js")),
    ];
    let forbidden = [
        r#"plugin.id === "league_of_legends""#,
        r#"plugin.id === "osu""#,
        r#"plugin.id === "cs2""#,
        "LOL_TYPE",
        "MARKER_TICK_VARS",
        "const MARKER_IMAGES =",
        "const MARKER_ICONS =",
        r#""Rounds""#,
        "summoner_spells",
        "item_build",
        "GAME_PLUGIN_SETTINGS_TAB_DEFINITIONS",
        "function renderOsuAccountSettingsTab",
        "function renderOsuPlaysSettingsTab",
        "function renderCs2GsiSettingsTab",
    ];
    for (filename, source) in &generic_renderers {
        for pattern in forbidden {
            assert!(
                !source.contains(pattern),
                "generic UI renderer {filename} must not contain hardcoded dead branch `{pattern}`"
            );
        }
    }
    let core = player_core_js();
    assert!(
        core.contains("const adaptLegacyGalleryCard =")
            && core.contains("const adaptLegacyMetadataGroups =")
            && core.contains("const pluginMarkerSublabel ="),
        "legacy sidecar translation and the allowlisted Round <N> sublabel helper must remain isolated inside player-core.js"
    );
}

#[test]
fn m3_cross_surface_parity_across_league_osu_cs2_group_uninstalled_and_mixed_clips() {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    let cs2_manifest = frozen_cs2_fixture_manifest();
    let host_cs2_tab = host_cs2_setup_tab_json();
    let injection_js = HOST_CS2_INJECTION_JS;
    let game_plugins_rs = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/game_plugins.rs"),
    )
    .expect("read src/game_plugins.rs");
    let league_json = game_plugins_rs
        .split("const LEAGUE_PROFILE_MANIFEST_JSON: &str = r#\"")
        .nth(1)
        .and_then(|rest| rest.split("\"#;").next())
        .expect("LEAGUE_PROFILE_MANIFEST_JSON");
    let osu_json = game_plugins_rs
        .split("const OSU_PROFILE_MANIFEST_JSON: &str = r#\"")
        .nth(1)
        .and_then(|rest| rest.split("\"#;").next())
        .expect("OSU_PROFILE_MANIFEST_JSON");

    ctx.eval(Source::from_bytes(
        br#"
        var currentClip = null;
        var activeGroupName = "";
        var gamePlugins = [];
        var gamePluginSettings = {};
        var timelineMarkerFilter = { defaultVisible: true, categories: new Map() };
        function customGameForRecordedGame() { return null; }
        "#,
    ))
    .unwrap();
    for file in [
        "presentation-core.js",
        "player-core.js",
        "gallery-search-core.js",
        "settings.js",
    ] {
        let src = read_ui_js(file);
        ctx.eval(Source::from_bytes(src.as_bytes())).unwrap();
    }
    ctx.eval(Source::from_bytes(
        b"var normalizeGameReviewSettings = PlayerCore.normalizeGameReviewSettings;",
    ))
    .unwrap();
    let app_core = read_ui_js("app-core.js");
    let astart = app_core.find("function rawClipMarkers(").unwrap();
    let aend = app_core.find("function clipAudioTracks(").unwrap();
    ctx.eval(Source::from_bytes(&app_core[astart..aend])).unwrap();
    let library = read_ui_js("library.js");
    let lstart = library.find("function pluginForGameId(").unwrap();
    let lend = library.find("function markerDisplayLabel(").unwrap();
    ctx.eval(Source::from_bytes(&library[lstart..lend])).unwrap();
    let cards = read_ui_js("library-cards.js");
    let cend = cards.find("function cloudVisibilityEl(").unwrap();
    ctx.eval(Source::from_bytes(&cards[..cend])).unwrap();
    let tstart = cards.find("function clipPreviewTicks(").unwrap();
    let tend = cards.find("function thumbGradient(").unwrap();
    ctx.eval(Source::from_bytes(&cards[tstart..tend])).unwrap();

    let script = format!(
        r#"JSON.stringify((() => {{
            const leagueManifest = {league_json};
            const osuManifest = {osu_json};
            const cs2Manifest = {cs2_manifest};
            const cs2SetupTab = {host_cs2_tab};
            {injection_js}
            const cs2ProducerId = cs2Manifest.id;
            gamePlugins = [
                {{ id: leagueManifest.id, name: leagueManifest.name, presentation: leagueManifest.presentation }},
                {{ id: osuManifest.id, name: osuManifest.name, presentation: osuManifest.presentation }},
                {{ id: cs2ProducerId, name: cs2Manifest.game_name, presentation: cs2Presentation }},
            ];
            gamePluginSettings = {{
                league_of_legends: {{ enabled: true, review: {{ enabled: true, match_events: {{ enabled: true }}, timeline_markers: {{ enabled: false }} }} }},
                osu: {{ enabled: true, review: {{ enabled: true }} }},
                [cs2ProducerId]: {{ enabled: true, review: {{ enabled: false }} }},
            }};

            // 1. League clip
            const leagueClip = {{
                path: "C:/lol.mp4", name: "session_lol.mp4", kind: "session", duration_s: 1200,
                game: {{ id: "league_of_legends", name: "League of Legends", queue: {{ category: "aram", label: "ARAM" }} }},
                markers: {{
                    duration_s: 1200,
                    player_summary: {{
                        player_name: "Dain", champion_name: "Ahri", team: "ORDER",
                        kills: 10, deaths: 2, assists: 8, creep_score: 180, game_time_s: 1200,
                        summoner_spells: [{{ name: "Flash", asset_key: "SummonerFlash" }}],
                        items: [{{ id: 3089, name: "Rabadon's Deathcap" }}],
                        participants: [
                            {{ player_name: "Dain", champion_name: "Ahri", team: "ORDER" }},
                            {{ player_name: "Ally", champion_name: "Lux", team: "ORDER" }},
                            {{ player_name: "Enemy", champion_name: "Zed", team: "CHAOS" }},
                        ]
                    }},
                    markers: [
                        {{ t_s: 40, kind: "ChampionAssist", actor: "Ally", victim: "Enemy", assisters: ["Dain"], involves_local_player: true }},
                        {{ t_s: 90, kind: "TurretKilled", actor: "Minion_T200LS29N0" }},
                    ],
                    bookmarks: [{{ t_s: 100 }}],
                }}
            }};

            // 2. osu! clip (with plays + empty plays)
            const osuClip = {{
                path: "C:/osu.mp4", name: "session_osu.mp4", kind: "session", duration_s: 180,
                game: {{ id: "osu", name: "osu!" }},
                markers: {{
                    duration_s: 180,
                    plays: [
                        {{ external_id: "1", t_start_s: 5, t_end_s: 80, artist: "xi", title: "Blue Zenith", difficulty: "FOUR DIMENSIONS", mods: ["HD", "HR"], star_rating: 7.27, beatmapset_id: 1, passed: true, rank: "S", accuracy: 0.99, pp: 500 }},
                        {{ external_id: "2", t_start_s: 90, t_end_s: 140, artist: "xi", title: "Freedom Dive", difficulty: "Another", mods: ["CL"], passed: false, rank: "F" }}
                    ]
                }}
            }};
            const osuEmptyClip = {{
                path: "C:/osu_empty.mp4", name: "session_osu_empty.mp4", kind: "session", duration_s: 60,
                game: {{ id: "osu", name: "osu!" }}, markers: {{ plays: [] }}
            }};

            // 3. CS2 clip (enabled explicitly when testing CS2 active, then disabled for uninstalled isolation)
            const cs2ExportedTrim = {{
                path: "C:/cs2_trim.mp4", name: "cs2_trim.mp4", kind: "trim", duration_s: 45,
                game: {{ id: "cs2", name: "Counter-Strike 2" }},
                plugin_summary: {{
                    producer_id: cs2ProducerId, game_key: "cs2", game_name: "Counter-Strike 2",
                    marker_count: 2, interval_count: 0, has_detail: true, partial: false,
                    card: {{ title: "Mirage", subtitle: "CT · 14-12", search_text: "de_mirage CT" }},
                    facets: [
                        {{ key: "map", label: "Map", value: "de_mirage", value_label: "Mirage" }},
                        {{ key: "team", label: "Team", value: "CT", value_label: "CT" }}
                    ],
                    ticks: [{{ t_s: 2, category: "info" }}, {{ t_s: 18, category: "kill" }}]
                }},
                plugin_data_v1: {{
                    producer_id: cs2ProducerId,
                    kinds: {{
                        round_start: {{ category: "info", label: "Round Start", glyph: "round_start" }},
                        player_kill: {{ category: "kill", label: "Kill", glyph: "crosshair" }}
                    }},
                    markers: [
                        {{ id: "r14", t_s: 2, kind: "round_start", label_override: "Round 14", allegiance: "neutral" }},
                        {{ id: "k1", t_s: 18, kind: "player_kill", actor: "Dain", target: "Enemy", badges: ["HS"], allegiance: "friendly" }}
                    ],
                    metadata_groups: [
                        {{ kind: "portrait", title: "Dain", subtitle: "CT · Mirage", stats: [{{ label: "K/D/A", value: "21/14/5" }}] }}
                    ]
                }}
            }};

            // 4. Uninstalled producer for CS2 (while the external cs2 plugin has review.enabled === false!) + Unknown game + Mixed clip
            const uninstalledCs2Clip = {{
                path: "C:/uninstalled_cs2.mp4", name: "uninstalled_cs2.mp4", kind: "replay", duration_s: 40,
                game: {{ id: "cs2", name: "Counter-Strike 2" }},
                plugin_summary: {{
                    producer_id: "community_cs2_v2", game_key: "cs2", game_name: "Counter-Strike 2",
                    marker_count: 0, interval_count: 1, has_detail: true,
                    card: {{ title: "Community Mirage" }},
                    facets: [{{ key: "map", label: "Map", value: "de_mirage", value_label: "Mirage" }}]
                }},
                plugin_data_v1: {{
                    producer_id: "community_cs2_v2",
                    intervals: [{{ id: "r1", t_start_s: 5, t_end_s: 35, title: "Round 1", exportable: true, url: "https://example.com/r/1" }}],
                    metadata_groups: [{{ kind: "portrait", title: "Dain", subtitle: "Community" }}]
                }}
            }};
            const unknownGameClip = {{
                path: "C:/unknown.mp4", name: "unknown.mp4", kind: "replay", duration_s: 30,
                game: {{ id: "custom_arena", name: "Custom Arena" }},
                plugin_summary: {{
                    producer_id: "custom_arena_plugin", game_key: "custom_arena", game_name: "Custom Arena",
                    marker_count: 1, card: {{ title: "Arena Win" }},
                    ticks: [{{ t_s: 12, category: "kill" }}]
                }}
            }};
            const mixedClip = {{
                path: "C:/mixed.mp4", name: "mixed.mp4", kind: "replay", duration_s: 40,
                game: {{ id: "cs2", name: "Counter-Strike 2" }},
                markers: {{ markers: [{{ t_s: 4, kind: "ChampionKill", actor: "Dain", involves_local_player: true }}], bookmarks: [{{ t_s: 25 }}] }},
                plugin_data_v1: {{
                    producer_id: "community_cs2_v2",
                    kinds: {{ bomb: {{ category: "objective", label: "Bomb Planted" }} }},
                    markers: [{{ id: "b1", t_s: 15, kind: "bomb", allegiance: "enemy" }}]
                }}
            }};

            // Search registry built from all manifests + clips
            const registry = GallerySearchCore.buildRegistry(gamePlugins, [leagueClip, osuClip, cs2ExportedTrim, uninstalledCs2Clip, unknownGameClip]);
            GallerySearchCore.setRegistry(registry);

            // League assertions (timeline_markers off -> only Bookmark on timeline, while match_events rail stays on!)
            const lolCard = clipGalleryCardPreview(leagueClip, "session", "Fallback");
            const lolTimelineKinds = clipMarkers(leagueClip).map((m) => m.kind);
            const lolRail = PlayerCore.resolveReviewRail(leagueClip, {{
                reviewEnabled: gameReviewEnabledForClip(leagueClip),
                reviewSettings: gameReviewSettingsForClip(leagueClip),
                presentation: pluginPresentationForClip(leagueClip),
                markers: clipMatchEventMarkers(leagueClip),
            }});
            const lolMeta = PlayerCore.resolveMetadataGroups(leagueClip, pluginPresentationForClip(leagueClip), {{
                reviewEnabled: gameReviewEnabledForClip(leagueClip),
            }});
            const lolFacetMatch = GallerySearchCore.clipMatchesFacet(leagueClip, {{ id: "league_of_legends::lol-type", producerId: "league_of_legends", key: "lol-type", value: "aram" }});

            // osu! assertions
            const osuCard = clipGalleryCardPreview(osuClip, "session", "Fallback");
            const osuRail = PlayerCore.resolveReviewRail(osuClip, {{
                reviewEnabled: gameReviewEnabledForClip(osuClip),
                presentation: pluginPresentationForClip(osuClip),
                plays: clipPlays(osuClip),
            }});
            const osuEmptyRail = PlayerCore.resolveReviewRail(osuEmptyClip, {{
                reviewEnabled: gameReviewEnabledForClip(osuEmptyClip),
                presentation: pluginPresentationForClip(osuEmptyClip),
                plays: clipPlays(osuEmptyClip),
            }});

            // Uninstalled CS2 assertions (WHILE the external cs2 plugin has review.enabled === false!)
            const uninstalledReviewOn = gameReviewEnabledForClip(uninstalledCs2Clip);
            const uninstalledPresentation = pluginPresentationForClip(uninstalledCs2Clip);
            const uninstalledCard = clipGalleryCardPreview(uninstalledCs2Clip, "replay", "Fallback");
            const uninstalledRail = PlayerCore.resolveReviewRail(uninstalledCs2Clip, {{
                reviewEnabled: uninstalledReviewOn,
                presentation: uninstalledPresentation,
            }});
            const uninstalledMeta = PlayerCore.resolveMetadataGroups(uninstalledCs2Clip, uninstalledPresentation, {{
                reviewEnabled: uninstalledReviewOn,
            }});

            // Unknown game & mixed sidecar assertions
            const unknownTicks = clipPreviewTicks(unknownGameClip, []);
            const mixedRail = PlayerCore.resolveReviewRail(mixedClip, {{
                reviewEnabled: gameReviewEnabledForClip(mixedClip),
                presentation: pluginPresentationForClip(mixedClip),
                markers: clipMatchEventMarkers(mixedClip),
            }});
            const mixedTimelineKinds = clipMarkers(mixedClip).map((m) => m.kind);

            // Enable CS2 review and verify CS2 card, ticks, facets, sublabel, metadata, and Group Review override
            gamePluginSettings[cs2ProducerId].review.enabled = true;
            const cs2TicksBeforeDetail = clipPreviewTicks(cs2ExportedTrim, []);
            const cs2FacetMatch = GallerySearchCore.clipMatchesFacet(cs2ExportedTrim, {{ id: "cs2::map", producerId: cs2ProducerId, key: "map", value: "de_mirage" }});
            const cs2Markers = clipMatchEventMarkers(cs2ExportedTrim);
            const cs2RoundSublabel = PlayerCore.pluginMarkerSublabel(cs2Markers[0]);
            const cs2Meta = PlayerCore.resolveMetadataGroups(cs2ExportedTrim, pluginPresentationForClip(cs2ExportedTrim), {{
                reviewEnabled: gameReviewEnabledForClip(cs2ExportedTrim),
            }});
            const groupOverridesCs2 = PlayerCore.resolveReviewRail(cs2ExportedTrim, {{
                activeGroup: {{ name: "Best of Mirage", members: [cs2ExportedTrim] }},
                reviewEnabled: true,
                presentation: pluginPresentationForClip(cs2ExportedTrim),
                markers: cs2Markers,
            }});
            const groupHidesMeta = PlayerCore.resolveMetadataGroups(cs2ExportedTrim, pluginPresentationForClip(cs2ExportedTrim), {{
                reviewEnabled: true,
                groupMode: true,
            }});

            return {{
                lolCardTitle: lolCard.title,
                lolTimelineKinds,
                lolRailMode: lolRail.mode,
                lolRailLayouts: lolRail.items.map((it) => it.view.layout),
                lolMetaTypes: lolMeta.map((g) => g.type),
                lolMetaLayouts: lolMeta.filter((g) => g.type === "icon_strip").map((g) => g.layout),
                lolFacetMatch,
                osuCardTitle: osuCard.title,
                osuCardSummary: osuCard.summary,
                osuRailMode: osuRail.mode,
                osuPlay0Mods: osuRail.items[0].mods,
                osuPlay1Mods: osuRail.items[1].mods,
                osuEmptyRailMode: osuEmptyRail.mode,
                uninstalledReviewOn,
                uninstalledPresentation,
                uninstalledCardTitle: uninstalledCard.title,
                uninstalledRailMode: uninstalledRail.mode,
                uninstalledRailTitle: uninstalledRail.title,
                uninstalledMetaLen: uninstalledMeta.length,
                unknownTicksLen: unknownTicks.length,
                mixedRailKinds: mixedRail.items.map((it) => it.marker.kind),
                mixedTimelineKinds,
                cs2TicksBeforeDetailLen: cs2TicksBeforeDetail.length,
                cs2FacetMatch,
                cs2RoundSublabel,
                cs2MetaTypes: cs2Meta.map((g) => g.type),
                groupOverrideMode: groupOverridesCs2.mode,
                groupHidesMetaLen: groupHidesMeta.length,
            }};
        }})())"#
    );

    let out = ctx
        .eval(Source::from_bytes(script.as_bytes()))
        .expect("eval M3 cross-surface parity test")
        .as_string()
        .expect("json string")
        .to_std_string_escaped();

    assert_eq!(
        out,
        r#"{"lolCardTitle":"10/2/8 | 9.0 CS/min","lolTimelineKinds":["Bookmark"],"lolRailMode":"events","lolRailLayouts":["duel","actor_event"],"lolMetaTypes":["portrait","icon_strip","stats","icon_strip"],"lolMetaLayouts":["stack","row"],"lolFacetMatch":true,"osuCardTitle":"2 submitted plays","osuCardSummary":"1 pass · 1 fail","osuRailMode":"intervals","osuPlay0Mods":"+HDHR","osuPlay1Mods":"","osuEmptyRailMode":"none","uninstalledReviewOn":true,"uninstalledPresentation":null,"uninstalledCardTitle":"Community Mirage","uninstalledRailMode":"intervals","uninstalledRailTitle":"Intervals","uninstalledMetaLen":1,"unknownTicksLen":1,"mixedRailKinds":["bomb"],"mixedTimelineKinds":["bomb","Bookmark"],"cs2TicksBeforeDetailLen":2,"cs2FacetMatch":true,"cs2RoundSublabel":"14","cs2MetaTypes":["portrait","stats"],"groupOverrideMode":"group","groupHidesMetaLen":0}"#
    );
}

/// DOM + settings stubs shared by the Developer Mode Boa tests. It only declares
/// globals, so it runs both inside an IIFE and at script top level.
const DEV_MODE_UI_STUB_JS: &str = r##"
            const elementsById = Object.create(null);
            function makeEl(tag, id) {
                const el = {
                    tagName: String(tag || "div").toUpperCase(),
                    id: id || "",
                    className: "",
                    textContent: "",
                    value: "",
                    type: "",
                    checked: false,
                    disabled: false,
                    hidden: false,
                    open: false,
                    tabIndex: 0,
                    dataset: Object.create(null),
                    attrs: Object.create(null),
                    children: [],
                    listeners: Object.create(null),
                    classList: {
                        add() {},
                        remove() {},
                        toggle() {},
                    },
                    setAttribute(k, v) { this.attrs[k] = String(v); },
                    appendChild(child) { this.children.push(child); return child; },
                    append(...nodes) { for (const n of nodes) this.children.push(n); },
                    replaceChildren(...nodes) { this.children = [...nodes]; },
                    addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); },
                    dispatch(type, event) { for (const fn of (this.listeners[type] || [])) fn({ target: this, ...(event || {}) }); },
                    querySelector() { return null; },
                    querySelectorAll() { return []; },
                    showModal() { this.open = true; },
                    close() { this.open = false; },
                };
                if (id) elementsById[id] = el;
                return el;
            }
            const ids = [
                "supported-games",
                "game-plugin-settings-dialog",
                "game-plugin-settings-title",
                "game-plugin-settings-subtitle",
                "game-plugin-settings-unreviewed-badge",
                "game-plugin-settings-tabs",
                "game-plugin-settings-body",
                "dev-plugins-panel",
                "dev-plugin-enabled",
                "dev-plugin-body",
                "dev-plugin-folder",
                "dev-plugin-browse",
                "dev-plugin-reload",
                "dev-plugin-remove",
                "dev-plugin-status",
                "dev-plugin-error",
                "dev-plugin-active-badge",
                "dev-plugin-approval-panel",
                "dev-plugin-approval-title",
                "dev-plugin-approval-list",
                "dev-plugin-approval-warning",
                "dev-plugin-approve",
                "dev-plugin-dismiss",
                "dev-plugin-logs-list",
                "dev-plugin-logs-refresh",
                "dev-plugin-logs-clear",
                "dev-plugin-github-url",
                "dev-plugin-github-install",
                "dev-plugin-github-feedback",
                "dev-plugin-github-approvals",
                "dev-plugin-github-installed",
                "dev-plugin-github-installed-list",
                "cs2-orphaned-cfg-banner",
                "cs2-orphaned-cfg-text",
                "cs2-orphaned-cfg-remove",
                "error",
            ];
            for (const id of ids) makeEl("div", id);

            globalThis.$ = (id) => elementsById[id] || null;
            globalThis.document = {
                createElement: (tag) => makeEl(tag, ""),
                querySelector: () => null,
                querySelectorAll: () => [],
            };
            globalThis.console = { log() {}, warn() {}, error() {} };
            globalThis.invoked = [];
            // Per-command overrides; a handler may return a promise or throw.
            globalThis.invokeHandlers = Object.create(null);
            globalThis.invoke = async (cmd, args) => {
                invoked.push([cmd, args || null]);
                if (invokeHandlers[cmd]) return invokeHandlers[cmd](args);
                if (cmd === "list_game_plugins") return globalThis.gamePlugins;
                if (cmd === "get_dev_plugin_logs") return { entries: [] };
                return null;
            };

            globalThis.settingsOpen = true;
            globalThis.gamePlugins = [];
            globalThis.gamePluginSettings = Object.create(null);
            globalThis.currentSettings = { games: { plugins: {} } };
            globalThis.settingsDraft = { games: { plugins: {} } };
            globalThis.settingsIndicatorBaseline = { games: { plugins: {} } };
            globalThis.clipsCache = [{ path: "clip1.mp4", _pluginDetailLoaded: true }];
            globalThis.currentClip = globalThis.clipsCache[0];
            globalThis.cachedReviewTimelineData = { stale: true };
            globalThis.gamePluginSettingsDialogPluginId = null;
            globalThis.gamePluginSettingsDialogTab = "general";
            globalThis.gamePluginSettingsDialogPlugin = () =>
                globalThis.gamePlugins.find((p) => p.id === globalThis.gamePluginSettingsDialogPluginId) || null;
            globalThis.defaultGamePluginSettings = (p) => ({
                enabled: Boolean(p && p.default_enabled),
                recording_mode: (p && p.default_recording_mode) || "replays_only",
                review: { enabled: true },
                config: {},
            });
            globalThis.normalizeGamePluginSettings = (s, p) => ({
                ...globalThis.defaultGamePluginSettings(p),
                ...(s || {}),
            });
            globalThis.gamePluginSetting = (p) =>
                globalThis.gamePluginSettings[p.id] || globalThis.defaultGamePluginSettings(p);
            globalThis.gamePluginSummary = (p) => (p && p.summary) || "";
            globalThis.gameIconEl = () => makeEl("span", "");
            globalThis.updateGameDetectionStatus = () => {};
            globalThis.syncSettingsChangeIndicators = () => {};
            globalThis.syncGamePluginSettingsDraft = () => {};
            globalThis.refreshReviewForSettingsChange = () => {};
            globalThis.renderClips = () => {};
            globalThis.renderReviewSideRail = () => {};
            globalThis.renderGameMetadataPanel = () => {};
            globalThis.renderMarkers = () => {};
            globalThis.stableSettingsSnapshot = (v) => v;
            globalThis.normalizeGamePluginReviewSettings = (r) => ({
                enabled: !r || r.enabled !== false,
            });
            globalThis.cs2GsiNotice = "";
            globalThis.cs2GsiStatus = null;
            globalThis.osuApiSettings = () => ({});
"##;

#[test]
fn m4_dev_mode_ui_badge_approval_logs_and_catalog_invalidation() {
    use boa_engine::{Context, Source};

    // 1. HTML + CSS contract: required Dev Mode controls, dialog badge, and explicit [hidden] rules.
    let html = index_html();
    for id in [
        "game-plugin-settings-unreviewed-badge",
        "dev-plugins-panel",
        "dev-plugin-enabled",
        "dev-plugin-body",
        "dev-plugin-folder",
        "dev-plugin-browse",
        "dev-plugin-reload",
        "dev-plugin-remove",
        "dev-plugin-approval-panel",
        "dev-plugin-approval-title",
        "dev-plugin-approval-list",
        "dev-plugin-approval-warning",
        "dev-plugin-approve",
        "dev-plugin-dismiss",
        "dev-plugin-logs-list",
        "dev-plugin-logs-refresh",
        "dev-plugin-logs-clear",
    ] {
        assert!(
            html.contains(&format!("id=\"{id}\"")),
            "ui/index.html missing required M4 Dev Mode element id={id:?}"
        );
    }
    assert!(
        html.contains(r#"<script src="settings-dev-plugins.js"></script>"#),
        "ui/index.html must load settings-dev-plugins.js"
    );

    let css = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/styles.css"))
        .expect("read ui/styles.css");
    for rule in [
        ".unreviewed-local-badge[hidden]",
        ".dev-plugin-body[hidden]",
        ".dev-plugin-error[hidden]",
        ".dev-plugin-approval[hidden]",
        ".dev-plugin-approval-warning[hidden]",
    ] {
        assert!(
            css.contains(rule),
            "ui/styles.css must explicitly hide {rule} (display rules defeat [hidden])"
        );
    }

    // 2. Boa + DOM-stub behavioral verification of:
    //    - Permanent "Unreviewed local plugin" badge in Supported Games row + Settings dialog header
    //      ONLY when `plugin.unreviewed_local === true` (never on built-in/bundled plugins).
    //    - Host-injected `cs2_gsi` Setup tab alongside local plugin's own non-secret `config.*` tab.
    //    - Dev Mode approval panel rendering initial/expanded permissions, extra-exe attribution warning,
    //      Approve passing exact `candidateId`, Dismiss, Reload, Remove, and hostile log text escaping.
    //    - `syncGamePluginCatalog` invalidating cached `_pluginDetailLoaded` on catalog swap.
    let mut ctx = Context::default();
    let plugins_js = read_ui_js("settings-game-plugins.js");
    let dev_js = read_ui_js("settings-dev-plugins.js");

    let harness = format!(
        r#"(function () {{
            {DEV_MODE_UI_STUB_JS}

            {plugins_js}
            {dev_js}

            const builtInPlugin = {{
                id: "league_of_legends",
                name: "League of Legends",
                summary: "LoL",
                default_enabled: true,
                default_recording_mode: "full_session",
                replays_only: false,
                unreviewed_local: false,
                presentation: {{ settings_tabs: [{{ id: "general", label: "General", controls: [] }}] }},
            }};
            const localCs2Plugin = {{
                id: "my_cs2_tracker",
                name: "Counter-Strike 2",
                summary: "Volunteer CS2",
                default_enabled: false,
                default_recording_mode: "replays_only",
                replays_only: true,
                unreviewed_local: true,
                presentation: {{
                    on_enable_workflow: "cs2_gsi_prompt_on_enable",
                    row_notice_provider: "cs2_gsi_status",
                    settings_tabs: [
                        {{ id: "cs2_gsi", label: "Setup", status_provider: "cs2_gsi_status", controls: [] }},
                        {{ id: "options", label: "Options", controls: [{{ type: "toggle", binding: "config.aces", label: "Track aces" }}] }},
                    ],
                }},
            }};

            syncGamePluginCatalog([builtInPlugin, localCs2Plugin]);
            const cacheInvalidated = !globalThis.clipsCache[0]._pluginDetailLoaded
                && globalThis.cachedReviewTimelineData === null;

            function findBadges(node) {{
                const found = [];
                if (node && node.className === "unreviewed-local-badge") found.push(node.dataset.unreviewedLocalBadge || node.textContent);
                for (const c of (node && node.children) || []) found.push(...findBadges(c));
                return found;
            }}
            const rowBadges = findBadges($("supported-games"));

            // Dialog badge hidden for built-in, visible for local plugin, and exposes injected cs2_gsi + local options tabs.
            showGamePluginSettingsDialog(builtInPlugin);
            const builtInDialogBadgeHidden = $("game-plugin-settings-unreviewed-badge").hidden;
            showGamePluginSettingsDialog(localCs2Plugin);
            const localDialogBadgeHidden = $("game-plugin-settings-unreviewed-badge").hidden;
            const localDialogTabIds = $("game-plugin-settings-tabs").children.map((b) => b.dataset.gamePluginSettingsTab);

            // Dev Mode panel: bind controls, apply pending approval state with extra-exe warning & hostile logs.
            bindDevPluginControls();
            applyDevPluginState({{
                enabled: true,
                folder: "C:\\plugins\\my_cs2",
                status: "pending_approval",
                active: null,
                pending_approval: {{
                    candidate_id: 42,
                    snapshot: {{
                        canonical_folder_path: "c:\\plugins\\my_cs2",
                        producer_id: "my_cs2_tracker",
                        game_key: "cs2",
                        game_name: "Counter-Strike 2",
                        telemetry_source: "cs2_gsi",
                        executable_names: ["cs2.exe", "cs2_launcher.exe"],
                        remote_image_origins: ["https://cdn.example.com"],
                        recording_mode: "replays_only",
                    }},
                    diff: {{
                        is_initial_grant: false,
                        requires_approval: true,
                        shrunk: false,
                        identity_or_folder_changed: false,
                        added_executables: ["cs2_launcher.exe"],
                        added_remote_image_origins: ["https://cdn.example.com"],
                        telemetry_source_changed: null,
                        recording_mode_changed: null,
                        extra_exe_attribution_warning: true,
                    }},
                }},
                error: null,
            }});
            const approvalVisible = !$("dev-plugin-approval-panel").hidden;
            const approvalItems = $("dev-plugin-approval-list").children.map((li) => li.textContent);
            const extraExeWarnVisible = !$("dev-plugin-approval-warning").hidden;

            // Clicking Approve sends exact candidateId=42; Dismiss calls dismiss_dev_plugin_approval; Reload calls reload_dev_plugin.
            $("dev-plugin-approve").dispatch("click");
            $("dev-plugin-dismiss").dispatch("click");
            $("dev-plugin-reload").dispatch("click");

            // Hostile log line is rendered purely via textContent (never HTML-interpreted).
            renderDevPluginLogs([
                {{ timestamp_ms: 1000, level: "warn", plugin_id: "my_cs2_tracker", message: "<img src=x onerror=alert(1)>" }},
            ]);
            const renderedLogText = $("dev-plugin-logs-list").children[0].children[1].textContent;

            return JSON.stringify({{
                cacheInvalidated,
                rowBadges,
                builtInDialogBadgeHidden,
                localDialogBadgeHidden,
                localDialogTabIds,
                approvalVisible,
                approvalItems,
                extraExeWarnVisible,
                invoked,
                renderedLogText,
            }});
        }})()"#
    );

    let out = ctx
        .eval(Source::from_bytes(harness.as_bytes()))
        .unwrap_or_else(|e| panic!("eval M4 Dev Mode UI behavioral test: {e}"))
        .as_string()
        .expect("json string")
        .to_std_string_escaped();
    let parsed: serde_json::Value = serde_json::from_str(&out).expect("parse json output");

    assert_eq!(parsed["cacheInvalidated"], true);
    assert_eq!(parsed["rowBadges"], serde_json::json!(["my_cs2_tracker"]));
    assert_eq!(parsed["builtInDialogBadgeHidden"], true);
    assert_eq!(parsed["localDialogBadgeHidden"], false);
    assert_eq!(
        parsed["localDialogTabIds"],
        serde_json::json!(["general", "cs2_gsi", "options"])
    );
    assert_eq!(parsed["approvalVisible"], true);
    assert_eq!(parsed["extraExeWarnVisible"], true);
    let items: Vec<&str> = parsed["approvalItems"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(items.iter().any(|s| s.contains("cs2_launcher.exe")));
    assert!(items.iter().any(|s| s.contains("https://cdn.example.com")));
    assert_eq!(
        parsed["invoked"],
        serde_json::json!([
            ["approve_dev_plugin_permissions", { "candidateId": 42 }],
            ["dismiss_dev_plugin_approval", null],
            ["reload_dev_plugin", null],
        ])
    );
    assert_eq!(parsed["renderedLogText"], "<img src=x onerror=alert(1)>");
}

/// Fixtures and DOM snapshot helpers for the Developer Mode GitHub UI tests.
const GITHUB_UI_HELPERS_JS: &str = r##"
globalThis.SHA_A = "abcdef0123456789abcdef0123456789abcdef01";
globalThis.SHA_B = "1234567890abcdef1234567890abcdef12345678";
const REPO = "Clipline-CC/clipline-plugin-cs2";
const baseSnapshot = {
  source: { kind: "github_repo", repo_id: 11, full_name: REPO },
  producer_id: "clipline_cs2", game_key: "cs2", game_name: "Counter-Strike 2",
  telemetry_source: "cs2_gsi", executable_names: ["cs2.exe"],
  remote_image_origins: ["https://cdn.example.com"], recording_mode: "replays_only",
};
const baseDiff = {
  is_initial_grant: true, requires_approval: true, shrunk: false, identity_or_folder_changed: false,
  added_executables: ["cs2.exe"], added_remote_image_origins: ["https://cdn.example.com"],
  telemetry_source_changed: null, recording_mode_changed: null, extra_exe_attribution_warning: false,
};
function approval(over = {}) {
  return {
    candidate_id: 7, producer_id: "clipline_cs2", full_name: REPO, source_url: "https://github.com/" + REPO,
    installed_ref: "v1.0.0", is_release_tag: true, commit_sha: SHA_A, from_sha: null, version: "1.0.0",
    is_update: false, is_reapproval: false, snapshot: baseSnapshot, diff: baseDiff, ...over,
  };
}
function installedRow(over = {}) {
  return {
    producer_id: "clipline_cs2", game_name: "Counter-Strike 2", repo_id: 11, full_name: REPO,
    source_url: "https://github.com/" + REPO, installed_ref: "v1.0.0", is_release_tag: true,
    commit_sha: SHA_A, version: "1.0.0", status: "active", shadowed_by: null, error: null,
    pending_candidate_id: null, unreviewed_local: true, ...over,
  };
}
function devState(over = {}) {
  return {
    enabled: true, folder: null, status: "unconfigured", active: null, pending_approval: null, error: null,
    installed_github_plugins: [], pending_github_approvals: [], ...over,
  };
}
globalThis.deferredCalls = {};
function deferred(name) {
  return new Promise((resolve, reject) => { deferredCalls[name] = { resolve, reject }; });
}
function click(el) { el.dispatch("click"); }
function approvalButton(card, i) { return $("dev-plugin-github-approvals").children[card].children[4].children[i]; }
function installedButton(row, i) { return $("dev-plugin-github-installed-list").children[row].children[4].children[i]; }
function callsTo(cmd) { return invoked.filter((c) => c[0] === cmd).map((c) => c[1]); }
function snap() {
  const feedback = $("dev-plugin-github-feedback");
  return JSON.stringify({
    feedback: { hidden: feedback.hidden, text: feedback.textContent, state: feedback.dataset.state },
    installDisabled: $("dev-plugin-github-install").disabled,
    url: $("dev-plugin-github-url").value,
    approvalsHidden: $("dev-plugin-github-approvals").hidden,
    approvals: $("dev-plugin-github-approvals").children.map((card) => ({
      candidateId: card.dataset.candidateId,
      title: card.children[0].textContent,
      source: card.children[1].textContent,
      items: card.children[2].children.map((li) => li.textContent),
      warningHidden: card.children[3].hidden,
      buttons: card.children[4].children.map((b) => b.textContent),
    })),
    installedHidden: $("dev-plugin-github-installed").hidden,
    installed: $("dev-plugin-github-installed-list").children.map((row) => ({
      head: row.children[0].children.map((c) => c.textContent),
      meta: row.children[1].textContent,
      notice: row.children[2].hidden ? "" : row.children[2].textContent,
      noticeStatus: row.children[2].dataset.status,
      upToDate: row.children[3].hidden ? "" : row.children[3].textContent,
      buttons: row.children[4].children.map((b) => b.textContent + (b.disabled ? " (disabled)" : "")),
    })),
  });
}
"##;

fn github_ui_context() -> boa_engine::Context {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    let setup = [
        DEV_MODE_UI_STUB_JS,
        &read_ui_js("settings-game-plugins.js"),
        &read_ui_js("settings-dev-plugins.js"),
        GITHUB_UI_HELPERS_JS,
    ]
    .join("\n");
    ctx.eval(Source::from_bytes(setup.as_bytes()))
        .unwrap_or_else(|e| panic!("load the Developer Mode UI: {e}"));
    ctx
}

/// Run `js`, let every promise it started settle, and return `expr` as JSON.
fn ui_step(ctx: &mut boa_engine::Context, js: &str, expr: &str) -> serde_json::Value {
    use boa_engine::Source;

    ctx.eval(Source::from_bytes(js.as_bytes()))
        .unwrap_or_else(|e| panic!("ui step failed: {e}\n{js}"));
    ctx.run_jobs().expect("run promise jobs");
    let out = ctx
        .eval(Source::from_bytes(format!("JSON.stringify({expr})").as_bytes()))
        .unwrap_or_else(|e| panic!("ui snapshot failed: {e}\n{expr}"))
        .as_string()
        .expect("json string")
        .to_std_string_escaped();
    serde_json::from_str(&out).expect("parse snapshot")
}

fn ui_snapshot(ctx: &mut boa_engine::Context, js: &str) -> serde_json::Value {
    let value = ui_step(ctx, js, "snap()");
    serde_json::from_str(value.as_str().expect("snap() returns JSON text")).expect("parse snap")
}

#[test]
fn dev_plugin_http_push_approval_and_installed_card_show_auth_details() {
    let mut ctx = github_ui_context();
    let view = ui_snapshot(&mut ctx, r#"
        const http = {
            telemetry_source: "loopback_http_push",
            telemetry_spec: { type: "loopback_http_push", auth_mode: "body_token",
                body_token_pointer: "/auth/~0token", ack_unauthorized_200: true },
        };
        applyDevPluginState(devState({
            pending_github_approvals: [approval({ snapshot: { ...baseSnapshot, ...http } })],
            installed_github_plugins: [installedRow({ ...http })],
        }));
    "#);
    for card in [
        view["approvals"][0]["items"].to_string(),
        view["installed"][0]["meta"].to_string(),
    ] {
        for text in ["Local HTTP Push", "body token", "/auth/~0token", "200"] {
            assert!(card.contains(text), "{card}");
        }
    }
}

#[test]
fn dev_plugin_log_tail_approval_shows_prefixes_locations_and_backscan() {
    let mut ctx = github_ui_context();
    let items = ui_step(&mut ctx, r#"
        applyDevPluginState(devState({ pending_approval: {
            candidate_id: 14, diff: baseDiff, snapshot: {
                ...baseSnapshot, telemetry_source: "log_file_tail",
                telemetry_spec: { type: "log_file_tail", line_prefixes: ["LogMatch: "],
                    known_locations: [{ root: "local_appdata", rel: "Game/Logs", filename_glob: "Game*.log" }],
                    backscan_bytes: 4096 },
            },
        } }));
    "#, "$('dev-plugin-approval-list').children.map(li => li.textContent)").to_string();
    for text in ["Local Log File Tail", "LogMatch: ", "Local AppData", "Game/Logs", "Game*.log", "4096"] {
        assert!(items.contains(text), "{items}");
    }
}

#[test]
fn dev_plugin_telemetry_change_shows_before_and_after_on_github_reapproval() {
    let mut ctx = github_ui_context();
    let view = ui_snapshot(&mut ctx, r#"
        applyDevPluginState(devState({ pending_github_approvals: [approval({
            is_reapproval: true, diff: { ...baseDiff, is_initial_grant: false,
                telemetry_source_changed: ["Local HTTP Push (bearer header)", "Local HTTP Push (body token /auth)"] },
        })] }));
    "#);
    let items = view["approvals"][0]["items"].to_string();
    assert!(items.contains("Local HTTP Push (bearer header) -> Local HTTP Push (body token /auth)"), "{items}");
}

#[test]
fn m4_dev_mode_github_ui_markup_and_hidden_rules() {
    let html = index_html();
    for id in [
        "dev-plugin-github-url",
        "dev-plugin-github-install",
        "dev-plugin-github-feedback",
        "dev-plugin-github-approvals",
        "dev-plugin-github-installed",
        "dev-plugin-github-installed-list",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "ui/index.html missing id={id:?}");
    }
    assert!(
        !html.contains("override-bundled-cs2") && !read_ui_js("settings-dev-plugins.js").contains("override_bundled_cs2"),
        "the obsolete bundled CS2 override control must stay removed"
    );
    let css = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/styles.css"))
        .expect("read ui/styles.css");
    for rule in [
        ".dev-plugin-github-feedback[hidden]",
        ".dev-plugin-github-list[hidden]",
        ".dev-plugin-github-installed[hidden]",
        ".dev-plugin-github-meta[hidden]",
        ".dev-plugin-github-notice[hidden]",
    ] {
        assert!(css.contains(rule), "ui/styles.css must explicitly hide {rule}");
    }
}

#[test]
fn m4_dev_mode_install_from_github_shows_loading_typed_errors_and_the_staged_approval() {
    let mut ctx = github_ui_context();
    let first = ui_snapshot(&mut ctx, "bindDevPluginControls(); applyDevPluginState(devState());");
    assert_eq!(first["approvalsHidden"], true);
    assert_eq!(first["installedHidden"], true);
    assert_eq!(first["feedback"]["hidden"], true);

    // An empty URL is rejected before the backend is called.
    let empty = ui_snapshot(&mut ctx, r#"click($("dev-plugin-github-install"));"#);
    assert_eq!(empty["feedback"]["state"], "error");
    assert!(empty["feedback"]["text"].as_str().unwrap().contains("Enter a GitHub repository URL"));

    // The request shows loading state, locks Install, and is single-flight.
    let loading = ui_snapshot(
        &mut ctx,
        r#"$("dev-plugin-github-url").value = "  https://github.com/Clipline-CC/clipline-plugin-cs2  ";
           invokeHandlers.stage_github_plugin = () => deferred("stage");
           click($("dev-plugin-github-install"));
           click($("dev-plugin-github-install"));"#,
    );
    assert_eq!(loading["feedback"]["state"], "loading");
    assert_eq!(loading["feedback"]["text"], "Downloading and checking the plugin...");
    assert_eq!(loading["installDisabled"], true);
    assert_eq!(
        ui_step(&mut ctx, "", r#"callsTo("stage_github_plugin")"#),
        serde_json::json!([{ "url": "https://github.com/Clipline-CC/clipline-plugin-cs2" }])
    );

    // The staged candidate becomes a reviewable approval card.
    let staged = ui_snapshot(
        &mut ctx,
        r#"deferredCalls.stage.resolve(devState({ pending_github_approvals: [
               approval({ diff: { ...baseDiff, extra_exe_attribution_warning: true } }),
           ] }));"#,
    );
    assert_eq!(staged["feedback"]["hidden"], true);
    assert_eq!(staged["installDisabled"], false);
    assert_eq!(staged["url"], "", "a successful stage clears the URL field");
    assert_eq!(staged["installedHidden"], true, "an unapproved candidate is not installed");
    assert_eq!(staged["approvalsHidden"], false);
    let card = &staged["approvals"][0];
    assert_eq!(card["candidateId"], "7");
    assert_eq!(card["title"], "Install Clipline-CC/clipline-plugin-cs2");
    assert_eq!(card["source"], "Release v1.0.0 · Commit abcdef0");
    assert_eq!(card["warningHidden"], false);
    assert_eq!(card["buttons"], serde_json::json!(["Approve & install", "Cancel"]));
    assert_eq!(
        card["items"],
        serde_json::json!([
            "Plugin ID: clipline_cs2 (game: Counter-Strike 2)",
            "Version: 1.0.0",
            "Executables: cs2.exe",
            "Telemetry source: CS2 Game State Integration",
            "Remote image origins: https://cdn.example.com",
            "Recording mode: replays_only",
        ])
    );

    // A typed backend error is shown inline and leaves the input and card alone.
    let failed = ui_snapshot(
        &mut ctx,
        r#"$("dev-plugin-github-url").value = "acme/missing";
           invokeHandlers.stage_github_plugin = () => {
             throw "acme/missing was not found on GitHub, or the repository is private";
           };
           click($("dev-plugin-github-install"));"#,
    );
    assert_eq!(failed["feedback"]["state"], "error");
    assert_eq!(
        failed["feedback"]["text"],
        "acme/missing was not found on GitHub, or the repository is private"
    );
    assert_eq!(failed["installDisabled"], false);
    assert_eq!(failed["url"], "acme/missing");
    assert_eq!(failed["approvals"].as_array().unwrap().len(), 1);

    // An unpublished branch commit is labelled as such.
    let branch = ui_snapshot(
        &mut ctx,
        r#"applyDevPluginState(devState({ pending_github_approvals: [
               approval({ is_release_tag: false, installed_ref: "main" }),
           ] }));"#,
    );
    assert_eq!(
        branch["approvals"][0]["source"],
        "Unreleased commit on branch main (not a tagged release) · Commit abcdef0"
    );

    // Turning Developer Mode off hides every GitHub surface.
    let off = ui_snapshot(
        &mut ctx,
        r#"applyDevPluginState(devState({ enabled: false, pending_github_approvals: [approval()],
               installed_github_plugins: [installedRow()] }));"#,
    );
    assert_eq!(off["approvalsHidden"], true);
    assert_eq!(off["installedHidden"], true);
}

#[test]
fn m4_dev_mode_approve_and_remove_keep_supported_games_and_orphaned_cfg_banner_in_sync() {
    let mut ctx = github_ui_context();
    // The plugin ships `default_enabled: true`, but the backend stores a fresh
    // install as disabled; the UI must adopt the backend's entry, not its default.
    ui_step(
        &mut ctx,
        r#"globalThis.csPlugin = {
             id: "clipline_cs2", name: "Counter-Strike 2", summary: "", default_enabled: true,
             default_recording_mode: "replays_only", replays_only: true, unreviewed_local: true,
             presentation: { settings_tabs: [{ id: "cs2_gsi", label: "Setup", controls: [] }] },
           };
           invokeHandlers.cs2_gsi_status = () => ({ cfg_path: "C:\\Steam\\cfg\\gamestate_integration_clipline.cfg" });
           bindDevPluginControls();
           applyDevPluginState(devState({ pending_github_approvals: [approval()] }));
           invokeHandlers.approve_github_plugin = () =>
             devState({
               installed_github_plugins: [installedRow()],
               updated_plugin_settings_id: "clipline_cs2",
             });
           invokeHandlers.get_settings = () => ({ games: { plugins: {
             clipline_cs2: { enabled: false, recording_mode: "replays_only", review: { enabled: true } },
           } } });
           invokeHandlers.list_game_plugins = () => [csPlugin];
           click(approvalButton(0, 0));"#,
        "null",
    );
    assert_eq!(
        ui_step(&mut ctx, "", r#"callsTo("approve_github_plugin")"#),
        serde_json::json!([{ "candidateId": 7 }])
    );
    let after_approve = ui_step(
        &mut ctx,
        "",
        r#"({
             approvals: $("dev-plugin-github-approvals").children.length,
             installed: $("dev-plugin-github-installed-list").children.length,
             catalog: gamePlugins.map((p) => p.id),
             enabledInSettings: currentSettings.games.plugins.clipline_cs2.enabled,
             enabledInDraft: settingsDraft.games.plugins.clipline_cs2.enabled,
             enabledInBaseline: settingsIndicatorBaseline.games.plugins.clipline_cs2.enabled,
             enabledInRow: gamePluginSetting(csPlugin).enabled,
             bannerHidden: $("cs2-orphaned-cfg-banner").hidden,
           })"#,
    );
    assert_eq!(
        after_approve,
        serde_json::json!({
            "approvals": 0, "installed": 1, "catalog": ["clipline_cs2"],
            "enabledInSettings": false, "enabledInDraft": false, "enabledInBaseline": false,
            "enabledInRow": false, "bannerHidden": true,
        })
    );

    // Remove deletes the backend entry, empties the catalog, and surfaces the
    // now-orphaned Steam cfg.
    ui_step(
        &mut ctx,
        r#"invokeHandlers.remove_github_plugin = () => devState({ updated_plugin_settings_id: "clipline_cs2" });
           invokeHandlers.get_settings = () => ({ games: { plugins: {} } });
           invokeHandlers.list_game_plugins = () => [];
           click(installedButton(0, 1));"#,
        "null",
    );
    assert_eq!(
        ui_step(&mut ctx, "", r#"callsTo("remove_github_plugin")"#),
        serde_json::json!([{ "producerId": "clipline_cs2" }])
    );
    let after_remove = ui_step(
        &mut ctx,
        "",
        r#"({
             installedHidden: $("dev-plugin-github-installed").hidden,
             catalog: gamePlugins.length,
             inSettings: Object.hasOwn(currentSettings.games.plugins, "clipline_cs2"),
             inDraft: Object.hasOwn(settingsDraft.games.plugins, "clipline_cs2"),
             inPluginMap: Object.hasOwn(gamePluginSettings, "clipline_cs2"),
             bannerHidden: $("cs2-orphaned-cfg-banner").hidden,
             bannerText: $("cs2-orphaned-cfg-text").textContent,
           })"#,
    );
    assert_eq!(after_remove["installedHidden"], true);
    assert_eq!(after_remove["catalog"], 0);
    assert_eq!(after_remove["inSettings"], false);
    assert_eq!(after_remove["inDraft"], false);
    assert_eq!(after_remove["inPluginMap"], false);
    assert_eq!(after_remove["bannerHidden"], false);
    assert!(after_remove["bannerText"].as_str().unwrap().contains("gamestate_integration_clipline.cfg"));

    // A failed removal reports through the shared Developer Mode error line.
    let error = ui_step(
        &mut ctx,
        r#"applyDevPluginState(devState({ installed_github_plugins: [installedRow()] }));
           invokeHandlers.remove_github_plugin = () => { throw "disk is read-only"; };
           click(installedButton(0, 1));"#,
        r#"[$("dev-plugin-error").textContent, $("dev-plugin-error").hidden]"#,
    );
    assert_eq!(error, serde_json::json!(["disk is read-only", false]));

    // Removing a local folder from pending_approval (where active is null) still
    // adopts the backend-disabled `enabled` flag when updated_plugin_settings_id
    // is returned, while preserving any unsaved review edits in the draft.
    ui_step(
        &mut ctx,
        r#"currentSettings = { games: { plugins: { clipline_cs2: { enabled: true, review: { enabled: true } } } } };
           settingsDraft = { games: { plugins: { clipline_cs2: { enabled: true, review: { enabled: false } } } } };
           settingsIndicatorBaseline = { games: { plugins: { clipline_cs2: { enabled: true, review: { enabled: true } } } } };
           gamePluginSettings.clipline_cs2 = { enabled: true, review: { enabled: false } };
           applyDevPluginState(devState({
             folder: "C:\\dev\\cs2",
             status: "pending_approval",
             active: null,
             installed_github_plugins: [installedRow()],
           }));
           invokeHandlers.remove_dev_plugin = () => devState({
             installed_github_plugins: [installedRow()],
             updated_plugin_settings_id: "clipline_cs2",
           });
           invokeHandlers.get_settings = () => ({ games: { plugins: { clipline_cs2: { enabled: false, review: { enabled: true } } } } });
           invokeHandlers.list_game_plugins = () => [csPlugin];
           click($("dev-plugin-remove"));"#,
        "null",
    );
    assert_eq!(
        ui_step(
            &mut ctx,
            "",
            r#"({
                 saved: currentSettings.games.plugins.clipline_cs2.enabled,
                 draft: settingsDraft.games.plugins.clipline_cs2.enabled,
                 baseline: settingsIndicatorBaseline.games.plugins.clipline_cs2.enabled,
                 live: gamePluginSettings.clipline_cs2.enabled,
                 draftReview: settingsDraft.games.plugins.clipline_cs2.review.enabled,
                 liveReview: gamePluginSettings.clipline_cs2.review.enabled,
               })"#
        ),
        serde_json::json!({
            "saved": false, "draft": false, "baseline": false, "live": false,
            "draftReview": false, "liveReview": false,
        }),
        "removing a pending local folder must clear enabled while keeping unsaved review edits intact"
    );
}

#[test]
fn m4_dev_mode_check_update_confirms_up_to_date_or_stages_a_reviewable_update() {
    let mut ctx = github_ui_context();
    ui_step(
        &mut ctx,
        r#"bindDevPluginControls();
           invokeHandlers.get_settings = () => ({ games: { plugins: {} } });
           applyDevPluginState(devState({ installed_github_plugins: [installedRow()] }));
           invokeHandlers.check_update_github_plugin = () => deferred("check");
           click(installedButton(0, 0));"#,
        "null",
    );
    let checking = ui_snapshot(&mut ctx, "");
    assert_eq!(checking["feedback"]["text"], "Checking GitHub for updates...");
    assert_eq!(checking["installDisabled"], true);
    assert_eq!(
        checking["installed"][0]["buttons"],
        serde_json::json!(["Checking... (disabled)", "Remove"])
    );

    let up_to_date = ui_snapshot(
        &mut ctx,
        r#"deferredCalls.check.resolve({ up_to_date: true, from_sha: SHA_A, to_sha: SHA_A,
               state: devState({ installed_github_plugins: [installedRow()] }) });"#,
    );
    assert_eq!(up_to_date["feedback"]["hidden"], true);
    assert_eq!(up_to_date["installed"][0]["upToDate"], "Up to date (abcdef0)");
    assert_eq!(up_to_date["installed"][0]["buttons"], serde_json::json!(["Check update", "Remove"]));
    assert_eq!(
        ui_step(&mut ctx, "", r#"callsTo("check_update_github_plugin")"#),
        serde_json::json!([{ "producerId": "clipline_cs2" }])
    );

    // A newer commit never auto-applies: it shows from -> to and waits for a click.
    let staged = ui_snapshot(
        &mut ctx,
        r#"invokeHandlers.check_update_github_plugin = () => ({
             up_to_date: false, from_sha: SHA_A, to_sha: SHA_B,
             state: devState({
               installed_github_plugins: [installedRow({ pending_candidate_id: 9 })],
               pending_github_approvals: [approval({
                 candidate_id: 9, is_update: true, from_sha: SHA_A, commit_sha: SHA_B,
                 version: "1.1.0", installed_ref: "v1.1.0",
                 snapshot: { ...baseSnapshot, executable_names: ["cs2.exe", "cs2_launcher.exe"] },
                 diff: { ...baseDiff, is_initial_grant: false, added_executables: ["cs2_launcher.exe"],
                         added_remote_image_origins: [] },
               })],
             }),
           });
           click(installedButton(0, 0));"#,
    );
    let card = &staged["approvals"][0];
    assert_eq!(card["title"], "Update Clipline-CC/clipline-plugin-cs2");
    assert_eq!(card["source"], "Release v1.1.0 · Commit abcdef0 → 1234567");
    assert_eq!(card["buttons"], serde_json::json!(["Apply update", "Cancel"]));
    assert!(card["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item == "New since your last approval — Executables: cs2_launcher.exe"));
    assert_eq!(staged["installed"][0]["upToDate"], "", "the up-to-date note is gone");
    assert_eq!(staged["installed"][0]["notice"], "An update is ready to review above.");

    ui_step(
        &mut ctx,
        r#"// Unsaved edit in Supported Games: user disabled clipline_cs2 in the form without saving yet,
           // while saved backend settings still have enabled: true.
           invokeHandlers.get_settings = () => ({ games: { plugins: { clipline_cs2: { enabled: true } } } });
           currentSettings = { games: { plugins: { clipline_cs2: { enabled: true } } } };
           settingsDraft = { games: { plugins: { clipline_cs2: { enabled: false } } } };
           gamePluginSettings.clipline_cs2 = { enabled: false };
           invokeHandlers.approve_github_plugin = () => devState({ installed_github_plugins: [installedRow({
             commit_sha: SHA_B, installed_ref: "v1.1.0", version: "1.1.0" })] });
           click(approvalButton(0, 0));"#,
        "null",
    );
    assert_eq!(
        ui_step(&mut ctx, "", r#"callsTo("approve_github_plugin")"#),
        serde_json::json!([{ "candidateId": 9 }])
    );
    assert_eq!(
        ui_step(
            &mut ctx,
            "",
            r#"({ draft: settingsDraft.games.plugins.clipline_cs2.enabled, live: gamePluginSettings.clipline_cs2.enabled })"#
        ),
        serde_json::json!({ "draft": false, "live": false }),
        "applying a GitHub update must preserve unsaved Supported Games draft edits"
    );
    let applied = ui_snapshot(&mut ctx, "");
    assert_eq!(applied["installed"][0]["meta"], "Clipline-CC/clipline-plugin-cs2 @ v1.1.0 (1234567)");
    assert_eq!(applied["approvalsHidden"], true);
}

#[test]
fn m4_dev_mode_lists_n_pending_approvals_after_backup_recovery_and_dismisses_by_candidate() {
    let mut ctx = github_ui_context();
    let recovered = ui_snapshot(
        &mut ctx,
        r#"bindDevPluginControls();
           invokeHandlers.get_settings = () => ({ games: { plugins: {} } });
           const names = ["alpha", "beta", "gamma"];
           applyDevPluginState(devState({
             installed_github_plugins: names.map((n, i) => installedRow({
               producer_id: n + "_plugin", game_name: n.toUpperCase(), full_name: "acme/" + n,
               pending_candidate_id: 21 + i, status: "pending_approval" })),
             pending_github_approvals: names.map((n, i) => approval({
               candidate_id: 21 + i, producer_id: n + "_plugin", full_name: "acme/" + n,
               is_reapproval: true })),
           }));"#,
    );
    let titles: Vec<_> = recovered["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|card| card["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Re-approve acme/alpha", "Re-approve acme/beta", "Re-approve acme/gamma"]);
    for (i, card) in recovered["approvals"].as_array().unwrap().iter().enumerate() {
        assert_eq!(card["candidateId"], (21 + i).to_string());
        assert_eq!(card["buttons"], serde_json::json!(["Approve", "Cancel"]));
        assert_eq!(recovered["installed"][i]["notice"], "Waiting for your approval above.");
    }

    // Each button sends its own card's candidateId.
    ui_step(
        &mut ctx,
        r#"invokeHandlers.approve_github_plugin = () => devState();
           invokeHandlers.dismiss_github_plugin_approval = () => devState();
           invokeHandlers.list_game_plugins = () => [];
           click(approvalButton(1, 0));
           click(approvalButton(2, 1));"#,
        "null",
    );
    assert_eq!(
        ui_step(&mut ctx, "", r#"callsTo("approve_github_plugin")"#),
        serde_json::json!([{ "candidateId": 22 }])
    );
    assert_eq!(
        ui_step(&mut ctx, "", r#"callsTo("dismiss_github_plugin_approval")"#),
        serde_json::json!([{ "candidateId": 23 }])
    );
}

#[test]
fn m4_dev_mode_installed_rows_carry_the_unreviewed_badge_and_status_notices() {
    let mut ctx = github_ui_context();
    let rows = ui_snapshot(
        &mut ctx,
        r#"applyDevPluginState(devState({ installed_github_plugins: [
             installedRow({ producer_id: "a_plugin", status: "shadowed", shadowed_by: "local_cs2" }),
             installedRow({ producer_id: "b_plugin", status: "tampered_or_error", error: "hash mismatch" }),
             installedRow({ producer_id: "c_plugin", status: "conflict", error: "duplicate executable cs2.exe" }),
             installedRow({ producer_id: "d_plugin" }),
           ] }));"#,
    );
    let installed = rows["installed"].as_array().unwrap();
    assert_eq!(installed.len(), 4);
    for row in installed {
        assert_eq!(row["head"][3], "Unreviewed", "the badge is permanent");
        assert_eq!(row["buttons"], serde_json::json!(["Check update", "Remove"]));
    }
    assert_eq!(
        installed[0]["notice"],
        "Shadowed by your local plugin local_cs2; it will not run until that plugin is removed."
    );
    assert_eq!(
        installed[1]["notice"],
        "Not loaded: hash mismatch. Remove it and install it again."
    );
    assert_eq!(installed[2]["notice"], "Not active: duplicate executable cs2.exe.");
    assert_eq!(installed[3]["notice"], "");
    assert_eq!(installed[1]["noticeStatus"], "tampered_or_error");
    assert_eq!(installed[0]["head"][1], "a_plugin");
    assert_eq!(installed[0]["meta"], "Clipline-CC/clipline-plugin-cs2 @ v1.0.0 (abcdef0)");
}

#[test]
fn electron_review_masks_reject_foreign_proxy_urls_and_preserve_cache_mode() {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(
        "var window = {clipline: {}}; var document = {documentElement: {dataset: {}}};",
    ))
    .unwrap();
    // Use the real script order: proxy routing is fixed when player-core loads.
    for tag in index_html().split("<script src=\"").skip(1) {
        let name = tag.split('"').next().unwrap();
        ctx.eval(Source::from_bytes(&read_ui_js(name))).unwrap();
        if name == "player-core.js" {
            break;
        }
    }
    let masks = ui_step(
        &mut ctx,
        r#"
        const clip = {plugin_data_v1: {producer_id: 'mod_tracker'}};
        const mask = proxyUrl => PlayerCore.resolveImageRef('https://cdn.example.com/pin.png', {sink: 'mask', proxyUrl});
        const installed = PlayerCore.clipImageProxy(clip, 'review', ['mod_tracker']);
        const offline = PlayerCore.clipImageProxy(clip, 'review', []);
        "#,
        r#"[mask(installed), mask(offline), mask(() => 'http://clipline-img.localhost/img?url=x'),
            mask(() => 'clipline-img://other/img?url=x')]"#,
    );
    assert_eq!(masks, serde_json::json!([
        "clipline-img://localhost/img?scope=mod_tracker&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fpin.png",
        "clipline-img://localhost/img?scope=mod_tracker&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Fpin.png",
        "", ""
    ]));
}

#[test]
fn plugin_event_rail_renders_dictionary_icons_through_the_review_proxy() {
    let mut ctx = plugin_icon_rail_context();
    assert_eq!(
        ui_step(
            &mut ctx,
            r#"gamePlugins = [{ id: "mod_tracker" }];
               renderPluginIconRail({
                   actor: "https://cdn.example.com/actor.png",
                   target: "data:image/png;base64,AAAA"
               }, "https://cdn.example.com/weapon.png");"#,
            "railNodes().filter((node) => node.tagName === 'IMG').map((img) => img.src)"
        ),
        serde_json::json!([
            "http://clipline-img.localhost/img?scope=mod_tracker&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Factor.png",
            "http://clipline-img.localhost/img?scope=mod_tracker&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fweapon.png",
            "data:image/png;base64,AAAA"
        ])
    );
}

#[test]
fn uninstalled_plugin_event_rail_uses_cached_icons_and_falls_back_to_the_glyph() {
    let mut ctx = plugin_icon_rail_context();
    assert_eq!(
        ui_step(
            &mut ctx,
            r#"renderPluginIconRail({ target: "https://cdn.example.com/cached.png" });"#,
            "railNodes().filter((node) => node.tagName === 'IMG').map((img) => img.src)"
        ),
        serde_json::json!([
            "http://clipline-img.localhost/img?scope=mod_tracker&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Fcached.png"
        ])
    );
    assert_eq!(
        ui_step(
            &mut ctx,
            "renderPluginIconRail({});",
            r#"railNodes().filter((node) => node.className === "game-event-kind-icon").map((node) => node.textContent)"#
        ),
        serde_json::json!(["★"])
    );
}

fn plugin_icon_rail_context() -> boa_engine::Context {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    for script in [
        DEV_MODE_UI_STUB_JS,
        &read_ui_js("presentation-core.js"),
        &player_core_js(),
        &read_ui_js("library.js"),
        &read_ui_js("library-rails.js"),
        r#"
        for (const id of ["review-side-rail", "review-side-rail-title", "review-side-rail-summary", "review-side-rail-list"]) {
            makeEl("div", id).closest = () => null;
        }
        globalThis.video = { currentTime: 0 };
        globalThis.activeGroupName = "";
        globalThis.fmtDur = PlayerCore.fmtDur;
        globalThis.markerStyle = PlayerCore.markerStyle;
        globalThis.syncGameEventRail = () => {};
        globalThis.pluginPresentationForClip = () => null;
        globalThis.gameReviewEnabledForClip = () => true;
        globalThis.gameReviewSettingsForClip = () => ({});
        globalThis.clipPlays = () => [];
        globalThis.reviewProxyUrlForClip = (clip) => PlayerCore.clipImageProxy(clip, "review", gamePlugins);
        globalThis.clipMatchEventMarkers = (clip) =>
            PlayerCore.pluginReviewMarkers(clip.plugin_data_v1, { proxyUrl: reviewProxyUrlForClip(clip) });
        function railNodes(root = $("review-side-rail-list")) {
            return [root, ...root.children.flatMap((child) => railNodes(child))];
        }
        function renderPluginIconRail(images, kindIcon = null) {
            currentClip = {
                duration_s: 10,
                plugin_data_v1: {
                    producer_id: "mod_tracker",
                    kinds: { hit: { category: "kill", label: "Hit", glyph: "★", icon_ref: kindIcon } },
                    images,
                    markers: [{
                        id: "hit", kind: "hit", t_s: 1, actor: "Alpha", target: "Bravo",
                        image_key: "actor", target_image_key: "target"
                    }]
                }
            };
            renderReviewSideRail(currentClip);
        }
        "#,
    ] {
        ctx.eval(Source::from_bytes(script.as_bytes()))
            .unwrap_or_else(|e| panic!("load the Review event rail: {e}"));
    }
    ctx
}

#[test]
fn m4_slice5_dom_sinks_mask_fallback_cache_refresh_and_offline_uninstalled_review() {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(
        br#"
        globalThis.window = {
            __TAURI__: {
                core: {
                    invoke: () => Promise.resolve(),
                    convertFileSrc: (p) => p
                },
                event: {
                    listen: () => Promise.resolve(() => {})
                },
                window: {
                    getCurrentWindow: () => ({})
                }
            },
            addEventListener: () => {}
        };
        globalThis.document = {
            getElementById: () => ({ addEventListener: () => {}, classList: { add() {}, remove() {}, toggle() {} }, style: {} }),
            querySelector: () => null,
            querySelectorAll: () => [],
            addEventListener: () => {}
        };
        globalThis.localStorage = { getItem: () => null, setItem: () => {} };
        "#,
    ))
    .expect("seed minimal browser globals for app-core.js");
    for script in [
        "desktop-core.js",
        "presentation-core.js",
        "player-core.js",
        "cloud-core.js",
        "gallery-window-core.js",
        "gallery-search-core.js",
        "gallery-card-core.js",
        "gallery-date-core.js",
        "gallery-nav-core.js",
        "window-lifecycle-core.js",
        "support-core.js",
        "window-picker-core.js",
        "app-core.js",
        "library.js",
        "library-cards.js",
        "library-rails.js",
        "review-timeline.js",
    ] {
        let js = read_ui_js(script);
        ctx.eval(Source::from_bytes(js.as_bytes()))
            .unwrap_or_else(|e| panic!("eval {script}: {e}"));
    }

    let main_src = main_js();
    assert!(
        main_src.contains(r#"listen("image-cache-updated""#)
            && main_src.contains("function handleImageCacheUpdated("),
        "main.js must listen for image-cache-updated and dispatch handleImageCacheUpdated"
    );
    let cache_handler_start = main_src
        .find("var imageCacheRefreshTimer = 0;")
        .expect("imageCacheRefreshTimer in main.js");
    let cache_handler_end = main_src[cache_handler_start..]
        .find(r#"listen("image-cache-updated""#)
        .map(|offset| cache_handler_start + offset)
        .expect("listen(image-cache-updated) in main.js");
    ctx.eval(Source::from_bytes(
        &main_src.as_bytes()[cache_handler_start..cache_handler_end],
    ))
    .expect("eval handleImageCacheUpdated from main.js");

    let out = ctx
        .eval(Source::from_bytes(
            r##"JSON.stringify((() => {
                class ClassList {
                    constructor() { this.set = new Set(); }
                    add(...xs) { for (const x of xs) for (const p of String(x).split(/\s+/)) if (p) this.set.add(p); }
                    remove(...xs) { for (const x of xs) this.set.delete(x); }
                    toggle(x, force) {
                        const on = force === undefined ? !this.set.has(x) : Boolean(force);
                        if (on) this.set.add(x); else this.set.delete(x);
                        return on;
                    }
                    contains(x) { return this.set.has(x); }
                }
                class StyleMap {
                    constructor() { this.map = new Map(); }
                    setProperty(k, v) { this.map.set(k, String(v)); }
                    getPropertyValue(k) { return this.map.get(k) || ""; }
                    removeProperty(k) { this.map.delete(k); }
                }
                class El {
                    constructor(tag, id = "") {
                        this.tagName = tag.toUpperCase();
                        this.id = id;
                        this.children = [];
                        this.classList = new ClassList();
                        this.style = new StyleMap();
                        this.dataset = {};
                        this.attrs = {};
                        this.listeners = {};
                        this.hidden = false;
                        this.disabled = false;
                        this.open = false;
                        this._textContent = "";
                        this._innerHTML = "";
                        this.src = "";
                        this.alt = "";
                        this.title = "";
                        this.type = "";
                        this.isConnected = true;
                        this.parentElement = null;
                    }
                    set className(v) { this.classList = new ClassList(); this.classList.add(v); }
                    get className() { return [...this.classList.set].join(" "); }
                    set textContent(v) { this._textContent = String(v); this._innerHTML = ""; this.children = []; }
                    get textContent() { return this._textContent; }
                    set innerHTML(v) { this._innerHTML = String(v); this._textContent = ""; this.children = []; }
                    get innerHTML() { return this._innerHTML; }
                    setAttribute(k, v) { this.attrs[k] = String(v); }
                    getAttribute(k) { return this.attrs[k] ?? null; }
                    appendChild(c) {
                        if (c && c._isFragment) {
                            for (const ch of c.children) this.appendChild(ch);
                            return c;
                        }
                        if (c) { c.parentElement = this; this.children.push(c); }
                        return c;
                    }
                    append(...xs) { for (const x of xs) this.appendChild(x); }
                    replaceChildren(...xs) { this.children = []; this._textContent = ""; this._innerHTML = ""; for (const x of xs) this.appendChild(x); }
                    remove() {
                        if (!this.parentElement) return;
                        this.parentElement.children = this.parentElement.children.filter((c) => c !== this);
                    }
                    addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
                    closest(sel) {
                        if (sel === ".review-body") return els["review-body"];
                        return null;
                    }
                    querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
                    querySelectorAll(sel) {
                        const out = [];
                        const walk = (n) => {
                            for (const c of n.children || []) {
                                if (sel === "img" && c.tagName === "IMG") out.push(c);
                                else if (sel.startsWith(".") && c.classList && c.classList.contains(sel.slice(1))) out.push(c);
                                walk(c);
                            }
                        };
                        walk(this);
                        return out;
                    }
                    scrollIntoView() {}
                    getBoundingClientRect() { return { left: 0, top: 0, width: 1000, height: 40 }; }
                }
                const els = {};
                for (const id of [
                    "review-body", "review-side-rail", "review-side-rail-toggle",
                    "review-side-rail-title", "review-side-rail-summary", "review-side-rail-list",
                    "game-metadata-panel", "game-metadata-fields",
                    "marker-layer", "timeline-marker-panel", "timeline-marker-list",
                    "timeline-marker-summary", "timeline-markers-visibility", "timeline-markers-bookmarks",
                    "prev-marker", "next-marker", "timeline", "play-block-layer", "error"
                ]) {
                    els[id] = new El("div", id);
                }
                globalThis.$ = (id) => els[id] || (els[id] = new El("div", id));
                globalThis.document = {
                    createElement: (tag) => new El(tag),
                    createDocumentFragment: () => ({ _isFragment: true, children: [], appendChild(c) { this.children.push(c); return c; } }),
                    querySelectorAll: () => [],
                };
                const probes = [];
                globalThis.Image = class FakeImage {
                    constructor() {
                        this.crossOrigin = "";
                        this.onerror = null;
                        this._src = "";
                        probes.push(this);
                    }
                    set src(v) { this._src = v; }
                    get src() { return this._src; }
                };
                globalThis.video = { currentTime: 0, duration: 120, play: () => Promise.resolve() };
                globalThis.dragging = false;
                globalThis.activeGroupName = "";
                globalThis.activeGroup = () => null;
                globalThis.timelineView = () => ({ start: 0, span: 120 });
                globalThis.percentForView = (t, start, span) => ((t - start) / span) * 100;
                globalThis.clipDuration = () => 120;
                globalThis.timelinePlayBlocks = new Map();
                globalThis.activeTimelinePlayIndex = -1;
                globalThis.renderedMarkerPanel = null;
                globalThis.timelineMarkerFilter = { defaultVisible: true, categories: new Map() };
                globalThis.gamePluginSettings = {};
                globalThis.customGames = [];
                globalThis.observePoster = () => {};
                globalThis.clipCloudRecord = () => null;
                globalThis.clipCloudVisibility = () => null;
                globalThis.selectMode = false;
                globalThis.gallerySource = "local";
                globalThis.GENERIC_GAME_ICON = "<svg></svg>";
                globalThis.CLIP_KIND_LABELS = { replay: "Replay", session: "Session", trim: "Trim", compilation: "Compilation" };
                globalThis.CLIP_KIND_ICONS = { replay: "<svg></svg>", session: "<svg></svg>", trim: "<svg></svg>", compilation: "<svg></svg>" };
                globalThis.fmtDur = (s) => `${Math.floor(s)}s`;
                globalThis.fmtTenths = (s) => `${Number(s).toFixed(1)}s`;
                globalThis.fmtMegabytes = (mb) => `${mb || 1} MB`;
                globalThis.fmtAgo = () => "1m ago";
                globalThis.formatClipTitle = () => "Clip";
                globalThis.clipKind = () => "replay";
                globalThis.markerDigest = () => "";
                globalThis.markerSummary = (ms) => `${ms.length} markers`;
                globalThis.playSummary = (ps) => `${ps.length} plays`;
                globalThis.playActiveIndex = () => -1;
                globalThis.gameEventActiveIndex = () => -1;
                globalThis.clampTime = (t, d) => Math.max(0, Math.min(d, t));
                globalThis.MARKER_LEAD_S = 1;
                globalThis.seekTo = () => {};
                globalThis.syncPlayState = () => {};
                globalThis.invoke = () => Promise.resolve();

                // 1. Installed plugin with presentation: null MUST still use mode=fetch in Review and mode=cache in Gallery.
                const manifestDataIcon = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
                globalThis.gamePlugins = [
                    { id: "acme_fps", name: "Acme FPS", icon: manifestDataIcon, presentation: null },
                    {
                        id: "league_of_legends",
                        name: "League of Legends",
                        icon: manifestDataIcon,
                        presentation: {
                            data_dragon: { version: "16.13.1" },
                            gallery: {
                                card: {
                                    icon: {
                                        type: "portrait",
                                        source: "player_summary.champion_name",
                                        asset_provider: "riot_data_dragon_champion_square",
                                        asset_key_format: "data_dragon_champion"
                                    }
                                }
                            },
                            metadata_panel: {
                                enabled: true,
                                fields: [
                                    {
                                        type: "portrait",
                                        label: "Champion",
                                        source: "player_summary.champion_name",
                                        asset_provider: "riot_data_dragon_champion_square",
                                        asset_key_format: "data_dragon_champion"
                                    }
                                ]
                            }
                        }
                    },
                    {
                        id: "osu",
                        name: "osu!",
                        icon: manifestDataIcon,
                        presentation: { play_rail: { enabled: true, title: "Set plays" } }
                    }
                ];

                const installedPluginClip = {
                    path: "C:\\clips\\acme.mp4",
                    name: "acme.mp4",
                    duration_s: 120,
                    size_mb: 12,
                    modified_unix: 1700000000,
                    game: { id: "acme_fps", name: "Acme FPS" },
                    plugin_summary: {
                        producer_id: "acme_fps",
                        game_name: "Acme FPS",
                        card: { title: "16-12", icon_ref: "https://cdn.example.com/card.png", search_text: "mirage ace" }
                    },
                    plugin_data_v1: {
                        producer_id: "acme_fps",
                        kinds: {
                            ace: { category: "spree", label: "Ace", glyph: "★", icon_ref: "https://cdn.example.com/ace.png" }
                        },
                        markers: [{ id: "m1", t_s: 30, kind: "ace" }],
                        metadata_groups: [
                            { kind: "portrait", title: "Striker", image_ref: "https://cdn.example.com/portrait.png" },
                            { kind: "icon_strip", title: "Gear", items: [{ label: "Rifle", value: "ak", icon_ref: "https://cdn.example.com/rifle.png" }] }
                        ]
                    }
                };
                const leagueClip = {
                    path: "C:\\clips\\lol.mp4",
                    name: "lol.mp4",
                    duration_s: 120,
                    size_mb: 10,
                    modified_unix: 1700000000,
                    game: { id: "league_of_legends", name: "League of Legends" },
                    markers: { player_summary: { champion_name: "Ahri", kills: 5, deaths: 1, assists: 7 } }
                };
                const osuClip = {
                    path: "C:\\clips\\osu.mp4",
                    name: "osu.mp4",
                    duration_s: 120,
                    size_mb: 10,
                    modified_unix: 1700000000,
                    game: { id: "osu", name: "osu!" },
                    markers: {
                        plays: [{ beatmapset_id: 555, artist: "Camellia", title: "Track", t_start_s: 10, t_end_s: 50, passed: true }]
                    }
                };

                // Gallery cards MUST use mode=cache; manifest icon stays data:.
                const pluginCardEl = clipCard(installedPluginClip);
                const pluginCardImg = pluginCardEl.querySelectorAll("img")[0].src;
                const leagueCardEl = clipCard(leagueClip);
                const leagueCardImg = leagueCardEl.querySelectorAll("img")[0].src;
                const manifestOnlyClip = {
                    path: "C:\\clips\\manifest.mp4",
                    name: "manifest.mp4",
                    duration_s: 30,
                    size_mb: 5,
                    modified_unix: 1700000000,
                    game: { id: "acme_fps", name: "Acme FPS" }
                };
                const manifestCardImg = clipCard(manifestOnlyClip).querySelectorAll("img")[0].src;

                // Review timeline marker mask + off-DOM anonymous Image() probe fallback on error.
                globalThis.currentClip = installedPluginClip;
                renderMarkers();
                const markerGlyph = els["marker-layer"].querySelectorAll(".glyph")[0];
                const maskBeforeError = markerGlyph.style.getPropertyValue("--marker-img");
                const probeCrossOrigin = probes[0] && probes[0].crossOrigin;
                const probeSrc = probes[0] && probes[0].src;
                probes[0].onerror();
                const maskAfterError = markerGlyph.style.getPropertyValue("--marker-img");
                const glyphHasImgAfterError = markerGlyph.classList.contains("img");
                const glyphTextAfterError = markerGlyph.textContent;

                // Review metadata panel (installed plugin portrait + icon_strip -> mode=fetch).
                renderGameMetadataPanel(installedPluginClip);
                const pluginMetaImgs = els["game-metadata-fields"].querySelectorAll("img").map((i) => i.src);

                // Review osu! play rail -> mode=fetch via scope=osu.
                globalThis.currentClip = osuClip;
                renderReviewSideRail(osuClip);
                const osuRailImg = els["review-side-rail-list"].querySelectorAll("img")[0].src;

                // Review event rail with manifest remote event_rail.icons + actor_icons -> both DOM <img> sinks use mode=fetch.
                gamePlugins.push({
                    id: "remote_rail_game",
                    name: "Remote Rail Game",
                    icon: manifestDataIcon,
                    presentation: {
                        marker_kinds: {
                            BossKill: { category: "objective", label: "Boss", rail: { layout: "actor_event", allegiance: "enemy" } }
                        },
                        event_rail: {
                            enabled: true,
                            title: "Boss events",
                            icons: { BossKill: "https://assets.ppy.sh/icons/boss.png" },
                            actor_icons: [{ match: "BossUnit", name: "Boss", asset: "https://assets.ppy.sh/icons/actor.png" }]
                        }
                    }
                });
                const remoteRailClip = {
                    path: "C:\\clips\\boss.mp4",
                    name: "boss.mp4",
                    duration_s: 120,
                    size_mb: 10,
                    modified_unix: 1700000000,
                    game: { id: "remote_rail_game", name: "Remote Rail Game" },
                    markers: {
                        markers: [{ t_s: 20, kind: "BossKill", actor: "BossUnit", involves_local_player: true }]
                    }
                };
                globalThis.currentClip = remoteRailClip;
                renderReviewSideRail(remoteRailClip);
                const remoteEventRailImgs = els["review-side-rail-list"].querySelectorAll("img").map((i) => i.src);

                // Offline interval-only plugin review & search (zero markers, no network).
                const intervalOnlyClip = {
                    path: "C:\\clips\\intervals.mp4",
                    name: "intervals.mp4",
                    duration_s: 120,
                    size_mb: 8,
                    modified_unix: 1700000000,
                    plugin_summary: {
                        producer_id: "acme_fps",
                        game_name: "Acme FPS",
                        interval_count: 1,
                        card: { title: "Match 1", search_text: "overtime mirage" }
                    },
                    plugin_data_v1: {
                        producer_id: "acme_fps",
                        intervals: [{ id: "r1", t_start_s: 10, t_end_s: 60, title: "Round 1", image_ref: "https://cdn.example.com/round.png" }]
                    }
                };
                const intervalCardPreview = clipGalleryCardPreview(intervalOnlyClip, "replay", "Replay");
                globalThis.currentClip = intervalOnlyClip;
                renderReviewSideRail(intervalOnlyClip);
                const intervalRailMode = els["review-side-rail"].dataset.railMode;
                const intervalRailImg = els["review-side-rail-list"].querySelectorAll("img")[0].src;

                // Fresh Review open after plugin uninstall: retained cached URL uses mode=cache; uncached null degrades to glyph.
                const uninstalledClip = {
                    path: "C:\\clips\\retired.mp4",
                    name: "retired.mp4",
                    duration_s: 120,
                    size_mb: 8,
                    modified_unix: 1700000000,
                    plugin_data_v1: {
                        producer_id: "retired_mod",
                        kinds: {
                            cached_k: { category: "kill", label: "Cached", glyph: "★", icon_ref: "https://cdn.retired.example/cached.png" },
                            uncached_k: { category: "death", label: "Uncached", glyph: "✕", icon_ref: null }
                        },
                        markers: [
                            { id: "m1", t_s: 15, kind: "cached_k" },
                            { id: "m2", t_s: 45, kind: "uncached_k" }
                        ],
                        metadata_groups: [
                            { kind: "portrait", title: "Hero", image_ref: "https://cdn.retired.example/hero.png" }
                        ]
                    }
                };
                globalThis.currentClip = uninstalledClip;
                renderMarkers();
                const retiredGlyphs = els["marker-layer"].querySelectorAll(".glyph");
                const retiredCachedMask = retiredGlyphs[0].style.getPropertyValue("--marker-img");
                const retiredUncachedMask = retiredGlyphs[1].style.getPropertyValue("--marker-img");
                const retiredUncachedText = retiredGlyphs[1].textContent;
                renderGameMetadataPanel(uninstalledClip);
                const retiredMetaImg = els["game-metadata-fields"].querySelectorAll("img")[0].src;

                // image-cache-updated refreshes gallery cards when local gallery is visible, and skips while Review is open.
                let renderClipsCalls = 0;
                const scheduledTimers = [];
                globalThis.renderClips = () => { renderClipsCalls += 1; };
                globalThis.setTimeout = (fn) => { scheduledTimers.push(fn); return scheduledTimers.length; };
                els["gallery-view"] = new El("div", "gallery-view");
                els["gallery-view"].hidden = false;
                globalThis.gallerySource = "local";
                handleImageCacheUpdated();
                handleImageCacheUpdated(); // debounced while timer is pending
                const debouncedTimerCount = scheduledTimers.length;
                scheduledTimers.shift()();
                const refreshWhenGalleryVisible = renderClipsCalls;
                els["gallery-view"].hidden = true; // Review open
                handleImageCacheUpdated();
                scheduledTimers.shift()();
                const refreshWhenReviewOpen = renderClipsCalls;

                return {
                    pluginCardImg,
                    leagueCardImg,
                    manifestCardImgIsData: manifestCardImg === manifestDataIcon,
                    maskBeforeError,
                    probeCrossOrigin,
                    probeSrc,
                    maskAfterError,
                    glyphHasImgAfterError,
                    glyphTextAfterError,
                    pluginMetaImgs,
                    osuRailImg,
                    remoteEventRailImgs,
                    intervalSearchText: intervalCardPreview.searchText,
                    intervalRailMode,
                    intervalRailImg,
                    retiredCachedMask,
                    retiredUncachedMask,
                    retiredUncachedText,
                    retiredMetaImg,
                    debouncedTimerCount,
                    refreshWhenGalleryVisible,
                    refreshWhenReviewOpen
                };
            })())"##.as_bytes(),
        ))
        .unwrap_or_else(|e| panic!("eval M4 Slice 5 DOM test: {e}"))
        .as_string()
        .expect("json string")
        .to_std_string_escaped();

    let v: serde_json::Value = serde_json::from_str(&out).expect("parse json");
    assert_eq!(
        v["pluginCardImg"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Fcard.png"
    );
    assert_eq!(
        v["leagueCardImg"],
        "http://clipline-img.localhost/img?scope=league_of_legends&mode=cache&url=https%3A%2F%2Fddragon.leagueoflegends.com%2Fcdn%2F16.13.1%2Fimg%2Fchampion%2FAhri.png"
    );
    assert_eq!(v["manifestCardImgIsData"], true);
    assert_eq!(
        v["maskBeforeError"],
        r#"url("http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Face.png")"#
    );
    assert_eq!(v["probeCrossOrigin"], "anonymous");
    assert_eq!(
        v["probeSrc"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Face.png"
    );
    assert_eq!(v["maskAfterError"], "");
    assert_eq!(v["glyphHasImgAfterError"], false);
    assert_eq!(v["glyphTextAfterError"], "★");
    assert_eq!(
        v["pluginMetaImgs"],
        serde_json::json!([
            "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fportrait.png",
            "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Frifle.png"
        ])
    );
    assert_eq!(
        v["osuRailImg"],
        "http://clipline-img.localhost/img?scope=osu&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Fbeatmaps%2F555%2Fcovers%2Flist.jpg"
    );
    assert_eq!(
        v["remoteEventRailImgs"],
        serde_json::json!([
            "http://clipline-img.localhost/img?scope=remote_rail_game&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Ficons%2Factor.png",
            "http://clipline-img.localhost/img?scope=remote_rail_game&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Ficons%2Fboss.png"
        ])
    );
    assert_eq!(v["intervalSearchText"], "overtime mirage");
    assert_eq!(v["intervalRailMode"], "intervals");
    assert_eq!(
        v["intervalRailImg"],
        "http://clipline-img.localhost/img?scope=acme_fps&mode=fetch&url=https%3A%2F%2Fcdn.example.com%2Fround.png"
    );
    assert_eq!(
        v["retiredCachedMask"],
        r#"url("http://clipline-img.localhost/img?scope=retired_mod&mode=cache&url=https%3A%2F%2Fcdn.retired.example%2Fcached.png")"#
    );
    assert_eq!(v["retiredUncachedMask"], "");
    assert_eq!(v["retiredUncachedText"], "✕");
    assert_eq!(
        v["retiredMetaImg"],
        "http://clipline-img.localhost/img?scope=retired_mod&mode=cache&url=https%3A%2F%2Fcdn.retired.example%2Fhero.png"
    );
    assert_eq!(v["debouncedTimerCount"], 1);
    assert_eq!(v["refreshWhenGalleryVisible"], 1);
    assert_eq!(v["refreshWhenReviewOpen"], 1);
}

#[test]
fn orphaned_cs2_cfg_banner_surfaces_removal_when_no_cs2_plugin_is_registered() {
    let html = index_html();
    assert!(
        html.contains(r#"id="cs2-orphaned-cfg-banner""#)
            && html.contains(r#"id="cs2-orphaned-cfg-text""#)
            && html.contains(r#"id="cs2-orphaned-cfg-remove""#),
        "index.html must include the host-owned orphaned CS2 config removal banner"
    );
    let js = read_ui_js("settings-game-plugins.js");
    assert!(
        js.contains("function hasRegisteredCs2GsiSetupTab(")
            && js.contains("function refreshOrphanedCs2CfgBanner(")
            && js.contains(r#"invoke("cs2_gsi_remove_cfg")"#),
        "settings-game-plugins.js must keep cs2_gsi_remove_cfg reachable when no CS2 tracker is registered"
    );
}
#[test]
fn plugin_connection_tab_uses_host_commands_and_plain_text() {
    use boa_engine::{Context, Source};
    let mut ctx = Context::default();
    let js = read_ui_js("settings-game-plugins.js");
    let harness = format!(r#"
        {DEV_MODE_UI_STUB_JS}
        {js}
        const commands = [];
        invokeHandlers.plugin_connection_status = (args) => {{
            commands.push(args.producerId);
            return {{ listening: true, port: 12345, endpoint: "http://127.0.0.1:12345/p/dota", has_token: true, setup_hint: "<b>literal</b>" }};
        }};
        globalThis.connectorTestRoot = renderDeclarativeSettingsTab(
            {{id: "dota"}}, {{id: "plugin_connection", controls: []}}, {{}});
        globalThis.connectorTestCommands = commands;
    "#);
    ctx.eval(Source::from_bytes(&harness)).unwrap();
    ctx.run_jobs().unwrap();
    let result = ctx.eval(Source::from_bytes(r#"
        JSON.stringify([connectorTestCommands, connectorTestRoot.children.flatMap(section =>
            section.children.map(node => node.textContent))])
    "#)).unwrap();
    let result = result.as_string().unwrap().to_std_string_escaped();
    assert!(result.contains("dota"));
    assert!(result.contains("Listening on 127.0.0.1:12345"));
    assert!(result.contains("<b>literal</b>"));
    assert!(result.contains("Copy token"));
}

#[test]
fn plugin_log_source_tab_requires_explicit_confirmation_and_displays_plain_text() {
    use boa_engine::{Context, Source};

    let mut ctx = Context::default();
    let js = read_ui_js("settings-game-plugins.js");
    let harness = format!(r#"
        {DEV_MODE_UI_STUB_JS}
        {js}
        const path = "C:/Games/<log>";
        const scope = "Folder matching WoWCombatLog*.txt";
        const source = {{ confirmed_path: null, candidates: [{{ path, scope }}], setup_hint: "<b>Enable logging</b>" }};
        invokeHandlers.plugin_log_source_status = () => source;
        invokeHandlers.plugin_log_source_confirm = (args) => ({{ ...source, confirmed_path: args.path }});
        invokeHandlers.plugin_log_source_clear = () => source;
        globalThis.logTestRoot = renderDeclarativeSettingsTab(
            {{id: "game"}}, {{id: "plugin_log_source", controls: []}}, {{}});
    "#);
    ctx.eval(Source::from_bytes(&harness)).unwrap();
    ctx.run_jobs().unwrap();
    let mut eval = |script: &str| ctx.eval(Source::from_bytes(script)).unwrap();
    assert_eq!(eval(r#"
        const [confirmed, hint, , detected, browse, clear] = logTestRoot.children[0].children;
        confirmed.textContent === "Not configured" && clear.disabled &&
            hint.textContent === "<b>Enable logging</b>" &&
            detected.children[0].children[0].textContent === `${path} (${scope})` &&
            browse.children[0].textContent === "Choose log file or folder..." &&
            invoked.length === 1
    "#).as_boolean(), Some(true));
    eval(r#"detected.children[0].children[1].dispatch("click")"#);
    ctx.run_jobs().unwrap();
    assert_eq!(ctx.eval(Source::from_bytes(r#"
        confirmed.textContent === path && !clear.disabled &&
            invoked[1][0] === "plugin_log_source_confirm" &&
            invoked[1][1].producerId === "game" && invoked[1][1].path === path
    "#)).unwrap().as_boolean(), Some(true));
    ctx.eval(Source::from_bytes(r#"clear.dispatch("click")"#)).unwrap();
    ctx.run_jobs().unwrap();
    assert_eq!(ctx.eval(Source::from_bytes(r#"
        confirmed.textContent === "Not configured" && clear.disabled &&
            invoked[2][0] === "plugin_log_source_clear"
    "#)).unwrap().as_boolean(), Some(true));
}

#[test]
fn gallery_recent_arrangement_uses_calendar_buckets() {
    let html = index_html();
    let date_core = html.find("src=\"gallery-date-core.js\"").expect("date core script");
    let app_core = html.find("src=\"app-core.js\"").unwrap();
    assert!(date_core < app_core, "pure date core loads before controllers");
    let gallery = read_ui_js("library-gallery.js");
    assert!(js_function_body(&gallery, "gallerySmartGroups").contains("GalleryDateCore.buckets(clips)"));
    assert!(!gallery.contains("Earlier this week"));
}

#[test]
fn gallery_quick_filters_combine_and_empty_states_offer_recovery() {
    let html = index_html();
    for required in [
        "class=\"gallery-filter-chips\" role=\"group\" aria-label=\"Filter clips\"",
        "data-filter=\"favorite\" type=\"button\" aria-pressed=\"false\"",
        "data-filter=\"marked\" type=\"button\" aria-pressed=\"false\"",
        "aria-label=\"Search clips\"",
    ] {
        assert!(html.contains(required), "missing {required}");
    }
    assert!(!html.contains("champions"), "search copy must stay game-neutral");
    let gallery = read_ui_js("library-gallery.js");
    let main = read_ui_js("main.js");
    assert!(main.contains("setGalleryQuickFilter(chip.dataset.filter)"));
    let apply = js_function_body(&gallery, "setGalleryQuickFilter");
    assert!(apply.contains("GallerySearchCore.applyQuickChip(galleryFilters, chip)"));
    let clear = js_function_body(&gallery, "clearGalleryFilters");
    for required in [
        "GallerySearchCore.initialQuickFilters()",
        "gallerySearchToken = null",
        "input.value = \"\"",
    ] {
        assert!(clear.contains(required), "clearGalleryFilters must reset {required}");
    }
    let render = js_function_body(&gallery, "renderClips");
    assert!(render.contains("GallerySearchCore.describeQuickFilters(galleryFilters"));
    assert!(render.contains("id: \"gallery-clear-filters\""));
    let cloud = js_function_body(&gallery, "renderCloudClips");
    assert!(cloud.contains("onAction: openCloudSettings"));
    assert!(read_ui_js("settings.js").contains("function openCloudSettings()"));
}

#[test]
fn gallery_cards_are_keyboard_reachable_with_one_roving_tab_stop() {
    let html = index_html();
    let nav = html.find("src=\"gallery-nav-core.js\"").expect("nav core script");
    assert!(nav < html.find("src=\"app-core.js\"").unwrap());
    let cards = read_ui_js("library-cards.js");
    let gallery = read_ui_js("library-gallery.js");
    let library = read_ui_js("library.js");
    for source in [js_function_body(&cards, "clipCard"), js_function_body(&cards, "cloudClipCard"), js_function_body(&library, "groupCard")] {
        assert!(source.contains("tabIndex = -1"), "cards join the roving tab stop, not the tab sequence");
        assert!(source.contains("dataset.cardKey"), "cards carry a stable key so focus survives re-render");
    }
    let clip_card = js_function_body(&cards, "clipCard");
    assert!(clip_card.contains("setAttribute(\"role\", \"button\")"));
    assert!(clip_card.contains("GalleryCardCore.ariaLabel("));
    assert!(clip_card.contains("fav.tabIndex = -1"), "the star stays out of the tab sequence");
    assert!(!clip_card.contains("card-del"), "no hover trash beside the favorite star");
    assert!(clip_card.contains("if (kind !== \"session\") thumb.appendChild(kindChip)"));
    assert!(!read_ui_js("styles.css").contains(".card-del"));

    let keydown = js_function_body(&gallery, "onGalleryGridKeydown");
    for required in [
        "ev.key === \"ContextMenu\" || (ev.key === \"F10\" && ev.shiftKey)",
        "ev.key === \"Enter\" || ev.key === \" \"",
        "ev.key === \"Delete\"",
        "GalleryNavCore.isNavigationKey(ev.key)",
        "GalleryNavCore.move(rects",
    ] {
        assert!(keydown.contains(required), "grid keydown must handle {required}");
    }
    let delete = js_function_body(&gallery, "deleteFocusedGalleryCard");
    assert!(delete.contains("deleteClip(card.dataset.clipPath)"), "Delete reuses the confirm-dialog path");
    assert!(delete.contains("bulkDeleteSelected()"));
    assert!(gallery.contains("grid.addEventListener(\"keydown\", onGalleryGridKeydown)"));
    assert!(js_function_body(&gallery, "renderLocalPage").contains("finishGalleryRender(root)"));
}

#[test]
fn gallery_toolbar_wraps_and_names_arrange_by() {
    let html = index_html();
    assert!(html.contains("<span>Arrange by</span>"));
    assert!(!html.contains("Group: "), "\"Group\" is reserved for user compilations");
    assert!(html.contains("<span>Sort</span>"));
    let css = styles_css();
    for selector in [".gallery-head", ".gallery-filter-row", ".gallery-filter-actions"] {
        assert_eq!(
            css_decl_value(css_rule_body(&css, selector), "flex-wrap"),
            Some("wrap"),
            "{selector} must wrap instead of clipping at the 960px minimum width"
        );
    }
    let search = css_rule_body(&css, ".gallery-search");
    assert!(search.contains("flex: 1 1 200px") && search.contains("min-width: 0"));
}

#[test]
fn bulk_bar_offers_organize_actions_with_delete_last() {
    let html = index_html();
    let bar_start = html.find("id=\"gallery-bulk-bar\"").expect("bulk bar");
    let bar = &html[bar_start..bar_start + html[bar_start..].find("</div>").unwrap()];
    let order: Vec<usize> = [
        "id=\"bulk-select-all\"",
        "id=\"bulk-clear\"",
        "id=\"bulk-favorite\"",
        "id=\"bulk-group\"",
        "id=\"bulk-upload\" type=\"button\" hidden",
        "id=\"bulk-delete\"",
    ]
    .iter()
    .map(|needle| bar.find(needle).unwrap_or_else(|| panic!("bulk bar missing {needle}")))
    .collect();
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "Delete is last, Upload before it");
    assert!(bar.matches("class=\"g-sep\"").count() >= 2, "Delete sits behind its own separator");
    assert!(html.contains("id=\"bulk-upload-dialog\" aria-labelledby=\"bulk-upload-title\""));
    assert!(html.contains("id=\"group-picker-title\""));

    let gallery = read_ui_js("library-gallery.js");
    let sync = js_function_body(&gallery, "syncBulkBar");
    assert!(sync.contains("upload.hidden = !cloudConnected()"), "Upload only while Cloud is connected");
    assert!(js_function_body(&gallery, "bulkToggleFavorite").contains("invoke(\"set_clip_favorite\""));
    let bulk_upload = js_function_body(&gallery, "submitBulkUpload");
    assert!(bulk_upload.contains("uploadClipToCloud(clip,"));
    assert!(
        !bulk_upload.contains("audioTrackIds"),
        "bulk uploads leave the audio selection to the backend: the saved Review choice, or the untouched file"
    );
    assert!(
        bulk_upload.contains("const expectedAccount = cloudAccountIdentity();")
            && bulk_upload.contains("if (accountKey !== cloudAccountKey())")
            && bulk_upload.contains("expectedAccount,"),
        "a bulk upload stays bound to the account it was confirmed for"
    );
    let cloud = read_ui_js("cloud.js");
    let upload = js_function_body(&cloud, "uploadClipToCloud");
    assert!(
        upload.contains("const expectedAccount = request.expectedAccount || cloudAccountIdentity();")
            && upload.contains("if (accountKey !== cloudAccountKey()) return;\n  setDeckStatus")
            && upload.contains("expectedAccount,\n      },"),
        "every upload names the account it was confirmed for"
    );
    let library = read_ui_js("library.js");
    assert!(js_function_body(&library, "submitGalleryGroupPicker").contains("invoke(\"add_to_group\""));
    assert!(js_function_body(&library, "submitGroupPicker").contains("if (groupPickerClips) return submitGalleryGroupPicker()"));
    let main = read_ui_js("main.js");
    for wire in ["$(\"bulk-favorite\")", "$(\"bulk-group\")", "$(\"bulk-upload\")"] {
        assert!(main.contains(wire), "main.js must wire {wire}");
    }
    let css = styles_css();
    let rule = css_rule_body(&css, ".gallery-bulk-bar {");
    assert!(!rule.contains("border-left"), "the bulk bar must not use a side-stripe accent");
    let rs = read_ui_js("../src/library/groups.rs");
    assert!(rs.contains("pub async fn add_to_group"));
    assert!(read_src_tree(&["app/dispatch.rs"]).contains("crate::library::groups::add_to_group"));
}

#[test]
fn clip_context_menu_is_grouped_labelled_and_keyboard_operable() {
    let html = index_html();
    let start = html.find("id=\"clip-context-menu\"").expect("context menu");
    let menu = &html[start..start + html[start..].find("</div>\n\n").unwrap()];
    assert!(menu.contains("role=\"menu\""));
    assert_eq!(menu.matches("role=\"separator\"").count(), 3, "Open | Share | Organize | Delete");
    assert_eq!(menu.matches("role=\"menuitem\"").count(), 14);
    let at = |needle: &str| menu.find(needle).unwrap_or_else(|| panic!("menu missing {needle}"));
    let sep: Vec<usize> = menu.match_indices("role=\"separator\"").map(|(i, _)| i).collect();
    assert!(at("id=\"clip-menu-select\"") < at("id=\"clip-menu-play\"") && at("id=\"clip-menu-play\"") < sep[0]);
    for share in ["clip-menu-copy-shareable", "clip-menu-copy\"", "clip-menu-upload", "clip-menu-open-cloud-page"] {
        let position = at(&format!("id=\"{share}"));
        assert!(sep[0] < position && position < sep[1], "{share} belongs to Share");
    }
    for organize in ["favorite", "add-to-group", "rename\"", "rename-file", "remove-group"] {
        let position = at(&format!("id=\"clip-menu-{organize}"));
        assert!(sep[1] < position && position < sep[2], "{organize} belongs to Organize");
    }
    assert!(sep[2] < at("id=\"clip-menu-delete\""));
    for label in [">Copy to share<", ">Copy original file<", ">Rename title<", ">Rename file…<", ">Add to group…<"] {
        assert!(menu.contains(label), "disambiguated label {label}");
    }
    assert!(!menu.contains(">Copy to clipboard<") && !menu.contains(">Copy shareable clip<"));

    let gallery = read_ui_js("library-gallery.js");
    let present = js_function_body(&gallery, "presentClipContextMenu");
    assert!(present.contains("syncContextMenuSeparators(menu)"));
    assert!(present.contains("clipContextKeyboardOrigin"), "keyboard-opened menus take focus");
    assert!(js_function_body(&gallery, "hideClipContextMenu").contains("restore.focus()"));
    let keys = js_function_body(&gallery, "onClipContextMenuKeydown");
    for key in ["ArrowDown", "ArrowUp", "Home", "End", "Tab"] {
        assert!(keys.contains(key), "menu keyboard handling covers {key}");
    }
    let main = read_ui_js("main.js");
    assert!(main.contains("$(\"clip-context-menu\").addEventListener(\"keydown\", onClipContextMenuKeydown)"));
    assert!(main.contains("openGalleryGroupPicker([clip])"));
    assert!(read_ui_js("styles.css").contains(".context-menu-sep"));
}

#[test]
fn review_overflow_menu_is_an_accessible_disclosure_that_hides_with_the_attribute() {
    let html = index_html();
    let css = styles_css();
    let main = main_js();
    let player = review_js();

    let toggle_start = html.find("id=\"review-more-toggle\"").expect("overflow toggle");
    let toggle_end = html[toggle_start..].find('>').map(|o| toggle_start + o).unwrap();
    let toggle = &html[toggle_start..toggle_end];
    assert!(
        toggle.contains("aria-haspopup=\"menu\"")
            && toggle.contains("aria-expanded=\"false\"")
            && toggle.contains("aria-controls=\"review-more-menu\"")
            && toggle.contains("aria-label=\"More actions\""),
        "the overflow toggle must announce itself as a menu button"
    );
    assert!(
        html.contains("id=\"review-more-menu\" class=\"context-menu review-more-menu\" role=\"menu\"")
            && (css.contains(".review-more-menu[hidden]") || css.contains(".context-menu[hidden]")),
        "the overflow menu must not be defeated by its own display rule"
    );
    assert!(
        css.contains(".share-button") && html.contains("<span>Copy to share</span>"),
        "Copy to share is a visible, labelled primary action"
    );
    for required in [
        "function reviewMoreMenuItems(",
        "function openReviewMoreMenu(",
        "function closeReviewMoreMenu(",
        "function onReviewMoreMenuKeydown(",
        "function reviewMoreMenuOpen(",
    ] {
        assert!(player.contains(required), "review-player.js must define {required}");
    }
    assert!(
        main.contains("if (reviewMoreMenuOpen() && !ev.target.closest(\"#review-more\")) closeReviewMoreMenu({ keepFocus: true });")
            && main.contains("closeReviewMoreMenu({ restoreFocus: true })"),
        "outside clicks dismiss the menu and keyboard dismissal returns focus to the toggle"
    );
    let transient = js_function_body(&player, "closeReviewTransientMenus");
    for close in ["closeReviewMoreMenu();", "closeMarkerClusterMenu();", "hideMarkerTooltip();"] {
        assert!(transient.contains(close), "transient review menus all close together: {close}");
    }
    for name in ["openClip", "closeReview", "suspendReviewPlayback"] {
        assert!(
            js_function_body(&player, name).contains("closeReviewTransientMenus();"),
            "{name} must not leave an open overflow/cluster menu or tooltip behind to swallow the next Escape"
        );
    }
}

#[test]
fn review_overflow_menu_keys_and_focus_hand_off_cleanly() {
    let main = main_js();
    let player = review_js();
    // Down/Up on the toggle enter an already-open menu at the first/last item.
    let toggle_keys = main
        .split("$(\"review-more-toggle\").addEventListener(\"keydown\"")
        .nth(1)
        .and_then(|rest| rest.split("$(\"review-more-menu\").addEventListener(\"keydown\"").next())
        .expect("toggle keydown handler");
    assert!(
        toggle_keys.contains("if (reviewMoreMenuOpen()) focusReviewMoreMenuItem(which);")
            && toggle_keys.contains("ev.key === \"ArrowDown\" ? \"first\" : \"last\""),
        "ArrowDown/ArrowUp on the toggle must not be swallowed while the menu is open"
    );
    assert!(js_function_body(&player, "focusReviewMoreMenuItem").contains("items[items.length - 1]?.focus()"));
    // The menu closes in the capture phase, before an item's handler opens a modal.
    assert!(
        main.contains("if (ev.target.closest(\"[role=menuitem]\")) closeReviewMoreMenu({ restoreFocus: true });
}, true);"),
        "close the overflow menu before the item runs so Delete's confirm returns focus to the toggle"
    );
}

#[test]
fn a_marker_stack_plays_on_click_and_lists_its_events_on_hover() {
    let timeline = read_ui_js("review-timeline.js");
    let play = js_function_body(&timeline, "playTimelineMarker");
    let touch_branch_end = play.find("return;
  }
  seekTo(").expect("touch branch returns before playing");
    assert!(
        play[touch_branch_end..].contains("seekTo(Number(button.dataset.markerTime) - MARKER_LEAD_S)")
            && !play[touch_branch_end..].contains("openMarkerClusterMenu"),
        "clicking a stack plays from its first event, like a single marker"
    );
    let bind = js_function_body(&timeline, "bindMarkerTooltips");
    assert!(
        bind.contains("hoverMarkerStack(marker)") && bind.contains("ev.pointerType !== \"touch\""),
        "hovering a stack lists its events"
    );
    assert!(
        bind.contains("ev.key !== \"ArrowDown\" && ev.key !== \"ArrowUp\"")
            && bind.contains("openMarkerClusterMenu(marker);"),
        "Down or Up on a focused stack opens the list from the keyboard"
    );
    let hover = js_function_body(&timeline, "hoverMarkerStack");
    assert!(
        hover.contains("openMarkerClusterMenu(marker, { focus: false })")
            && hover.contains("MARKER_MENU_HOVER_OPEN_MS"),
        "a hovered list doesn't steal focus or flash while the pointer passes"
    );
    assert!(
        js_function_body(&timeline, "bindMarkerMenuHover").contains("\"pointerenter\", cancelMarkerMenuHover")
            && js_function_body(&timeline, "leaveMarkerStack").contains("MARKER_MENU_HOVER_CLOSE_MS"),
        "the list waits for the pointer to travel from the stack to it"
    );
    assert!(js_function_body(&timeline, "openMarkerClusterMenu")
        .contains("if (focus) menu.querySelector(\"button\")?.focus();"));
    let main = main_js();
    assert!(
        main.contains("closeMarkerClusterMenu({ restoreFocus: ev.detail === 0 })"),
        "only a keyboard pick hands focus back to the stack"
    );
    assert!(
        main.contains("closeMarkerClusterMenu({ restoreFocus: $(\"marker-cluster-menu\").contains(document.activeElement) })"),
        "Escape on a hovered list leaves focus where the user had it"
    );
    assert!(
        play.contains("ev?.pointerType === \"touch\" && button.classList.contains(\"marker-cluster\")")
            && play.contains("openMarkerClusterMenu(button, { focus: false })"),
        "touch has no hover, so a tap on a stack lists its events"
    );
    assert!(
        js_function_body(&timeline, "bindTimelineButtons").contains("activate(button, ev);"),
        "activation knows which pointer clicked"
    );
}

#[test]
fn open_context_menus_and_cluster_menus_own_the_keyboard() {
    let main = main_js();
    let gallery = read_ui_js("library-gallery.js");
    let keys = js_function_body(&gallery, "onClipContextMenuKeydown");
    assert!(
        keys.matches("ev.stopPropagation();").count() >= 2,
        "context menu keys (including Tab) must not reach the player shortcuts behind it"
    );
    let stop = main.find("if (!$(\"clip-context-menu\").hidden) return;").expect("guard in the review key handler");
    let escape = main.find("hideClipContextMenu();
      return;").expect("escape closes the context menu");
    assert!(escape < stop, "Escape still closes the open context menu before the guard");
    let timeline = read_ui_js("review-timeline.js");
    let cluster = js_function_body(&timeline, "onMarkerClusterMenuKeydown");
    assert!(
        cluster.contains("ev.key === \"Tab\"") && cluster.contains("closeMarkerClusterMenu({ restoreFocus: true })"),
        "Tab closes the cluster menu"
    );
}

#[test]
fn marker_cluster_menu_scrolls_and_truncates_instead_of_outgrowing_the_window() {
    let css = styles_css();
    let menu = css_rule_body(&css, ".marker-cluster-menu {
  display: grid;");
    assert!(menu.contains("max-height: min(260px, 50vh)") && menu.contains("overflow-y: auto"));
    let item = css_rule_body(&css, ".marker-cluster-menu button");
    assert!(item.contains("text-overflow: ellipsis") && item.contains("overflow: hidden"));
    let timeline = read_ui_js("review-timeline.js");
    let place = js_function_body(&timeline, "placeOverTimeline");
    assert!(
        place.find("el.style.left = \"0px\"").expect("reset") < place.find("el.offsetWidth").expect("measure"),
        "reset `left` before measuring so a tooltip near the right edge is not shrink-wrapped"
    );
    let open = js_function_body(&timeline, "openMarkerClusterMenu");
    assert!(open.contains("item.title = text") && open.contains("aria-label"), "truncated rows keep the full text");
}

#[test]
fn trim_mode_frames_the_marker_and_escape_leaves_it_before_closing_the_clip() {
    let main = main_js();
    let timeline = read_ui_js("review-timeline.js");
    let enter = js_function_body(&timeline, "setSimpleTrimMode");

    assert!(
        enter.contains("PlayerCore.trimEntryRange({")
            && enter.contains("activeMarkerS: markerFraming ? selectedGameEventTime : null")
            && enter.contains("PlayerCore.trimEntryWithBound({")
            && enter.contains("remembered: rememberedTrim")
            && enter.contains("rememberedTrim = "),
        "entering Trim frames the active marker or playhead and leaving remembers the range"
    );
    assert!(
        main.contains("if (simpleTrimMode) setSimpleTrimMode(false);\n      else closeReview();"),
        "the first Escape only leaves Trim mode; the next one closes the clip"
    );
    assert!(
        main.contains("setSimpleTrimMode(true, { framing: \"playhead\", bound: \"in\" })")
            && main.contains("setSimpleTrimMode(true, { framing: \"playhead\", bound: \"out\" })"),
        "the I/O keys frame the playhead and apply their bound before zooming, not the nearest marker"
    );
    let review = review_js();
    for forgotten_in in ["openClip", "closeReview", "suspendReviewPlayback"] {
        let body = js_function_body(&review, forgotten_in);
        assert!(
            body.contains("forgetRememberedTrim();"),
            "{forgotten_in} must drop a remembered Trim range so it never leaks into another clip"
        );
    }
}

#[test]
fn timeline_markers_show_tooltips_and_cluster_when_they_would_overlap() {
    let html = index_html();
    let css = styles_css();
    let timeline = read_ui_js("review-timeline.js");

    let ruler = html.find("id=\"ruler\"").expect("ruler");
    let tooltip = html.find("id=\"marker-tooltip\"").expect("marker tooltip");
    let menu = html.find("id=\"marker-cluster-menu\"").expect("cluster menu");
    let timeline_main_end = html[ruler..].find("</div>").map(|o| ruler + o).unwrap();
    assert!(
        ruler < tooltip && tooltip < menu && timeline_main_end < tooltip + 1,
        "the tooltip and cluster menu sit after the ruler inside the timeline stack"
    );
    assert!(
        html.contains("id=\"marker-tooltip\" class=\"marker-tooltip\" role=\"presentation\" aria-hidden=\"true\"")
            && html.contains("role=\"menu\" aria-label=\"Markers at this time\""),
        "the tooltip is decorative (labels carry the accessible name) and the cluster list is a menu"
    );
    let render = js_function_body(&timeline, "renderMarkers");
    assert!(
        render.contains("PlayerCore.clusterTimelineMarkers(")
            && render.contains("marker-badge")
            && render.contains("aria-haspopup"),
        "markers render from clusters with a count badge and an openable list"
    );
    assert!(
        timeline.contains("function bindMarkerTooltips(")
            && timeline.contains("layer.addEventListener(\"pointerover\"")
            && timeline.contains("layer.addEventListener(\"focusin\""),
        "tooltips show for both pointer hover and keyboard focus"
    );
    assert!(
        js_function_body(&timeline, "bindTimelineButtons")
            .contains("selector !== \".marker\" && !button.title"),
        "markers use the custom tooltip, not a second native title"
    );
    assert!(
        css.contains(".marker:focus-visible") && css.contains(".marker-badge"),
        "focused markers and the count badge are styled"
    );
}

#[test]
fn help_dialog_has_a_visible_trigger_and_a_proper_heading_outline() {
    let html = index_html();
    let css = styles_css();

    assert!(
        html.contains("id=\"keys-open\"")
            && html.contains("title=\"Keyboard shortcuts (?)\"")
            && html.contains("aria-haspopup=\"dialog\""),
        "keyboard help needs a visible button, not just the ? shortcut"
    );
    let dialog_start = html.find("id=\"keys-dialog\"").expect("keys dialog");
    let dialog_end = html[dialog_start..].find("</dialog>").map(|o| dialog_start + o).unwrap();
    let dialog = &html[dialog_start..dialog_end];
    assert!(
        dialog.contains("aria-labelledby=\"keys-title\"")
            && dialog.contains("<h2 id=\"keys-title\">Keyboard shortcuts</h2>")
            && !dialog.contains("<h4")
            && dialog.matches("<h3>").count() == 4,
        "the help dialog is an h2 with h3 sections, no skipped levels"
    );
    assert!(
        css.contains(".keys-head h2") && css.contains(".keys-grid h3"),
        "the heading selectors must follow the markup"
    );
    assert!(
        main_js().contains("$(\"keys-open\").addEventListener(\"click\", () => $(\"keys-dialog\").showModal());"),
        "the button opens the same dialog as the ? key"
    );
}

#[test]
fn export_result_row_offers_next_steps_and_upload_only_when_connected() {
    let clips = read_ui_js("review-clips.js");
    let body = js_function_body(&clips, "showExportResult");
    assert!(
        body.contains("PlayerCore.exportSuccessText(exportedClip.duration_s)")
            && body.contains("label: \"Copy to share\"")
            && body.contains("label: \"Show in folder\"")
            && body.contains("...(cloudConnected() ? [{ label: \"Upload\"")
            && body.contains("EXPORT_RESULT_MS"),
        "the result line reports the new length and lists Copy to share, Show in folder and (when connected) Upload"
    );
    let app_core = read_ui_js("app-core.js");
    assert!(
        js_function_body(&app_core, "setDeckStatus").contains("setDeckResultActions([]);"),
        "any later status must retire the result actions"
    );
    assert!(
        styles_css().contains(".deck-result-actions[hidden] { display: none; }"),
        "the result row must respect the hidden attribute"
    );
}

#[test]
fn settings_shell_is_fixed_height_with_six_merged_tabs() {
    let html = index_html();
    let css = styles_css();
    let settings_js = read_ui_js("settings.js");

    // F28: six tabs; Hotkeys, Misc and Cloud now live inside other panels.
    let nav_start = html.find("id=\"settings-tabs\"").expect("settings tabs");
    let nav = &html[nav_start..nav_start + html[nav_start..].find("</nav>").unwrap()];
    assert_eq!(nav.matches("role=\"tab\"").count(), 6, "settings must keep six tabs");
    for gone in ["settings-tab-hotkeys", "settings-tab-misc", "settings-tab-cloud"] {
        assert!(!html.contains(gone), "{gone} was merged into another tab");
    }
    let panel = |name: &str| {
        let start = html
            .find(&format!("id=\"settings-panel-{name}\""))
            .expect("settings panel");
        let end = html[start..]
            .find("<div class=\"settings-section")
            .map_or(html.len(), |offset| start + offset);
        &html[start..end]
    };
    assert!(panel("capture").contains("id=\"set-hotkey\""), "Hotkeys live in Capture");
    assert!(panel("capture").contains("id=\"set-bookmark-hotkey\""));
    assert!(panel("general").contains("id=\"play-first-run-wizard\""), "wizard replay lives in General");
    assert!(panel("storage").contains("id=\"cloud-connect\""), "Cloud lives in Storage & cloud");
    assert!(panel("storage").contains("id=\"settings-group-cloud\""));
    assert!(
        settings_js.contains("openSettingsTab(\"settings-tab-storage\", { scrollTo: \"settings-group-cloud\" })"),
        "openCloudSettings must land on the Cloud group"
    );

    // F17: the shell has a fixed height (not max-height) so the tab bar never jumps.
    let shell = css_rule_body(&css, ".settings-popup-shell {");
    assert!(css_decl_value(shell, "height").is_some_and(|value| value.starts_with("min(720px")));
    assert!(css_decl_value(shell, "max-height").is_none());
    assert!(
        read_ui_js("main.js").contains("document.querySelector(\"#settings-page .settings-body\").scrollTop = 0"),
        "switching tabs must reset the body scroll"
    );

    // F40: the discard warning carries urgency with weight and an icon, not a glow.
    let warning = css_rule_body(&css, ".settings-discard-warning {");
    assert!(css_decl_value(warning, "text-shadow").is_none());
    assert!(css.contains(".settings-discard-warning::before"));
}

#[test]
fn compact_review_layout_keeps_the_picture_large_at_the_minimum_window() {
    let css = styles_css();
    let narrow = &css[css.find("@media (max-width: 980px) {\n  .review-body {").expect("980px review block")..];
    let narrow = &narrow[..narrow.find("\n.stage-frame {").expect("end of 980px block")];
    // The events strip is sized to its cards (capped), with the title beside them.
    assert!(narrow.contains("grid-template-rows: minmax(0, 1fr) minmax(0, auto)"));
    assert!(!narrow.contains("minmax(112px, 22vh)"), "the strip must not reserve a fixed 22vh");
    assert!(narrow.contains("grid-template-columns: auto minmax(0, 1fr)"), "title and cards share one row");
    assert!(narrow.contains("max-height: max(112px, 22vh)"));
    // The transport tightens up at a small picture so it stays a single row.
    let compact = &css[css.find("@container stage (max-width: 520px)").expect("compact transport query")..];
    let compact = &compact[..compact.find("\n}\n").unwrap()];
    assert!(compact.contains(".transport button { width: 30px; height: 30px; padding: 6px; }"));
    assert!(compact.contains("#rate-select { width: 64px;"));
}

#[test]
fn every_id_styled_modal_shares_the_dialog_chrome_and_scrim() {
    let html = index_html();
    let css = styles_css();
    // Dialogs styled by class carry a `class=`; the rest must be in the shared
    // `#id, ... { width; border; background }` and `::backdrop` lists, or the
    // browser draws a raw UA dialog with a black backdrop.
    let mut checked = 0;
    for chunk in html.split("<dialog id=\"").skip(1) {
        let id = chunk.split('"').next().unwrap();
        let tag = chunk.split('>').next().unwrap();
        if tag.contains("class=") {
            continue;
        }
        checked += 1;
        assert!(css.contains(&format!("#{id},
")) || css.contains(&format!("#{id} {{")), "#{id} needs the shared dialog chrome");
        assert!(css.contains(&format!("#{id}::backdrop")), "#{id} needs the shared dialog scrim");
    }
    assert!(checked >= 10, "the dialog scan found the id-styled dialogs");
    assert!(css.contains("#bulk-upload-dialog,
"), "the bulk upload dialog is in the shared chrome list");
}

#[test]
fn danger_text_hovers_keep_readable_text_on_their_tint() {
    let css = styles_css();
    for selector in [".context-menu button.danger-text:hover", ".gallery-bulk-bar button.danger-text:hover"] {
        let body = css_rule_body(&css, selector);
        assert!(body.contains("color: var(--text)"), "{selector} must not stay red on its red tint");
    }
}

#[test]
fn flex_and_grid_display_rules_do_not_defeat_the_hidden_attribute() {
    let css = styles_css();
    assert!(css.contains(".inline-icon-button[hidden] { display: none; }"));
    assert!(css.contains(".region-box[hidden] { display: none; }"));
    let player = review_js();
    assert!(
        js_function_body(&player, "beginClipRename").contains("if (activeGroup()) return;"),
        "a group review has no single title to rename"
    );
    assert!(!css.contains("#marker-count"), "the dead #marker-count rule is gone");
}

#[test]
fn bulk_selection_tracks_filters_and_favorite_runs_once_with_real_errors() {
    let gallery = read_ui_js("library-gallery.js");
    let render = js_function_body(&gallery, "renderClips");
    assert!(
        render.contains("GalleryWindowCore.pruneSelection(selectedClipPaths, filtered)"),
        "a filter/search change must drop selected clips the gallery no longer shows"
    );
    let favorite = js_function_body(&gallery, "bulkToggleFavorite");
    assert!(
        favorite.contains("if (bulkFavoriteRunning) return;")
            && favorite.contains("$(\"bulk-favorite\").disabled = true;")
            && favorite.contains("failures.push(`${clip.name || clip.path}: ${String(e)}`)")
            && favorite.contains("setError(failures.join("),
        "bulk favorite is single-flight and keeps each clip's raw error as Details"
    );
    let delete_focus = js_function_body(&gallery, "deleteFocusedGalleryCard");
    assert!(
        delete_focus.contains("GalleryNavCore.nearestOrder(cards.length, index)")
            && delete_focus.contains("|| galleryCards(root)[0]"),
        "focus falls back to the nearest remaining card, never the body"
    );
    assert!(
        gallery.contains("search: gallerySearch,"),
        "the empty state describes the committed search, not an uncommitted draft"
    );
    let library = read_ui_js("library.js");
    let submit = js_function_body(&library, "submitGalleryGroupPicker");
    let add = submit.find("invoke(\"add_to_group\"").expect("add_to_group");
    let refresh = submit.find("await refresh()").expect("refresh");
    assert!(
        submit[refresh..].contains("setError(String(error))") && !submit[add..refresh].contains("await refresh"),
        "a refresh failure after the dialog closed is an app error, not a write into the closed dialog"
    );
    assert!(
        library.contains("$(\"error-detail\").textContent\n        || $(\"error\").textContent"),
        "the group picker shows the raw detail, not the generic toast line"
    );
}

#[test]
fn pointer_dismissal_and_rename_escape_do_not_steal_focus_or_close_the_clip() {
    let main = main_js();
    let player = review_js();
    assert!(
        main.contains("closeReviewMoreMenu({ keepFocus: true })")
            && js_function_body(&player, "closeReviewMoreMenu").contains("!keepFocus &&"),
        "clicking the video dismisses the overflow menu without returning focus to the toggle"
    );
    let escape = main
        .split("if (ev.code === \"Escape\") {")
        .nth(1)
        .expect("escape block in the review key handler");
    let rename = escape.find("closest(\"#clip-title-edit\")").expect("rename guard");
    let context = escape.find("$(\"clip-context-menu\").hidden").expect("context menu guard");
    assert!(
        rename < context && escape[rename..context].contains("cancelClipRename();"),
        "Escape inside the inline rename cancels the rename before anything else handles it"
    );
}

#[test]
fn search_focus_ring_wraps_the_whole_field() {
    let css = styles_css();
    // The visible control is the bordered field (icon + tokens + input), so the
    // keyboard ring must outline it rather than the borderless inner input.
    assert_eq!(
        css_decl_value(
            css_rule_body(&css, ".gallery-search-field input:focus-visible"),
            "outline"
        ),
        Some("none")
    );
    let field = css_rule_body(&css, ".gallery-search-field:has(input:focus-visible)");
    assert_eq!(css_decl_value(field, "outline"), Some("2px solid var(--accent)"));
}

#[test]
fn changed_setting_highlight_is_evenly_inset_and_paint_only() {
    let css = styles_css();
    // Rows with vertical-only padding paint the highlight on a pseudo-element
    // that extends past the text by the same 16px as the vertical padding.
    let pseudo = css_rule_body(&css, ".setting-row::before");
    assert_eq!(css_decl_value(pseudo, "inset"), Some("0 -16px -1px"));
    assert_eq!(css_decl_value(pseudo, "opacity"), Some("0"));
    assert_eq!(
        css_decl_value(css_rule_body(&css, ".setting-row.compact::before"), "inset-inline"),
        Some("-12px")
    );
    assert_eq!(
        css_decl_value(css_rule_body(&css, ".setting-row.setting-changed::before"), "opacity"),
        Some("1")
    );
    // Toggling the changed state must not change geometry (see the perf guard
    // in glows_and_meters_avoid_per_frame_layout_and_paint).
    let row = css_rule_body(&css, ".setting-row.setting-changed");
    for property in ["padding", "padding-inline", "margin", "margin-inline", "inset"] {
        assert_eq!(css_decl_value(row, property), None, "{property} would relayout the row");
    }
}

#[test]
fn app_status_floats_over_content_clear_of_each_views_controls() {
    use boa_engine::{Context, Source};

    // Toasts used to take their own grid row, so every message pushed the
    // whole view up. They now overlay the content cell and JS picks an anchor
    // that keeps them off the active view's controls.
    let css = styles_css();
    let status = css_rule_body(&css, ".app-status {");
    assert_eq!(css_decl_value(status, "grid-area"), Some("1 / 2"));
    assert_eq!(css_decl_value(status, "pointer-events"), Some("none"));
    assert!(css_rule_body(&css, ".app-status > *").contains("pointer-events: auto"));
    assert!(css_rule_body(&css, ".app-status[data-anchor=\"top\"]").contains("align-self: start"));

    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(read_ui_js("feedback.js").as_bytes()))
        .expect("eval feedback.js");
    let out = ctx
        .eval(Source::from_bytes(
            br#"JSON.stringify([
                // Gallery: sit 8px above the pagination bar.
                appStatusPlacement({ mainTop: 32, mainBottom: 760, paginationTop: 716 }),
                // Review: tuck under the header, off the transport and timeline.
                appStatusPlacement({ mainTop: 32, mainBottom: 760, reviewHeadBottom: 100, paginationTop: 716 }),
                // Settings popup open: bottom gutter, whatever is behind it.
                appStatusPlacement({ mainTop: 32, mainBottom: 760, settingsOpen: true, reviewHeadBottom: 100 }),
                // Nothing measurable (empty library, first paint).
                appStatusPlacement({ mainTop: 32, mainBottom: 760 }),
            ])"#,
        ))
        .expect("eval placement")
        .as_string()
        .expect("json string")
        .to_std_string_escaped();
    assert_eq!(
        out,
        r#"[{"anchor":"bottom","offset":52},{"anchor":"top","offset":76},{"anchor":"bottom","offset":12},{"anchor":"bottom","offset":12}]"#
    );
}
