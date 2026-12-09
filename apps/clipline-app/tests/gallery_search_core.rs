//! Behavioral tests for dynamic Library search-facet tokens in
//! `ui/gallery-search-core.js`.

use boa_engine::{Context, Source};
use std::fs;
use std::path::Path;

const LEAGUE_PLUGIN_JSON: &str = r#"{
    "id": "league_of_legends",
    "name": "League of Legends",
    "presentation": {
        "search_facets": [{
            "key": "lol-type",
            "prefixes": ["lol type", "loltype"],
            "chip_label": "LoL Type",
            "hint": "Ranked, ARAM, Replay, …",
            "values": [
                { "value": "ranked-solo-duo", "label": "Ranked Solo/Duo" },
                { "value": "ranked-flex", "label": "Ranked Flex" },
                { "value": "normal", "label": "Normal" },
                { "value": "aram", "label": "ARAM" },
                { "value": "arena", "label": "Arena" },
                { "value": "custom", "label": "Custom" },
                { "value": "replay", "label": "Replay" },
                { "value": "other", "label": "Other" },
                { "value": "unknown", "label": "Unknown" }
            ]
        }]
    }
}"#;

const CS2_PLUGIN_JSON: &str = r#"{
    "id": "cs2",
    "name": "Counter-Strike 2",
    "presentation": {
        "search_facets": [
            { "key": "map", "prefixes": ["map"], "chip_label": "Map", "hint": "Mirage, Inferno, …" },
            {
                "key": "team",
                "prefixes": ["team"],
                "chip_label": "Team",
                "hint": "CT, T",
                "values": [
                    { "value": "CT", "label": "CT" },
                    { "value": "T", "label": "T" }
                ]
            }
        ]
    }
}"#;

fn context() -> Context {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/gallery-search-core.js");
    let source = fs::read_to_string(path).expect("read ui/gallery-search-core.js");
    let mut context = Context::default();
    context
        .eval(Source::from_bytes(&source))
        .expect("gallery-search-core.js evaluates without DOM or Tauri globals");
    context
}

fn eval(context: &mut Context, expression: &str) -> String {
    context
        .eval(Source::from_bytes(expression))
        .unwrap_or_else(|error| panic!("eval `{expression}`: {error}"))
        .to_string(context)
        .expect("stringify result")
        .to_std_string_escaped()
}

fn eval_json(context: &mut Context, expression: &str) -> String {
    eval(context, &format!("JSON.stringify({expression})"))
}

fn hydrate_league(ctx: &mut Context) {
    eval(
        ctx,
        &format!(
            "GallerySearchCore.setRegistry(GallerySearchCore.buildRegistry([{LEAGUE_PLUGIN_JSON}], []))"
        ),
    );
}

#[test]
fn empty_catalog_startup_has_no_hardcoded_filters() {
    let mut ctx = context();
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.matchingFilters('')"), "[]");
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('lol').kind"), "\"query\"");
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('jinx').kind"), "\"query\"");
}

#[test]
fn league_manifest_hydrates_lol_type_prefixes_values_and_present_scoping() {
    let mut ctx = context();
    hydrate_league(&mut ctx);

    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('').kind"), "\"empty\"");
    assert_eq!(
        eval_json(&mut ctx, "GallerySearchCore.matchingFilters('').map((item) => item.key)"),
        "[\"lol-type\"]"
    );
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('lol').kind"), "\"filters\"");
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('LoL Type').kind"), "\"filters\"");
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('loltype:').kind"), "\"values\"");
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('LoL Type:').kind"), "\"values\"");
    assert_eq!(
        eval_json(&mut ctx, "GallerySearchCore.inspect('lol type: ar').valueDraft"),
        "\"ar\""
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "GallerySearchCore.matchingValues('league_of_legends::lol-type', 'ar', null).map((item) => item.value)"
        ),
        "[\"aram\",\"arena\"]"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "GallerySearchCore.matchingValues('league_of_legends::lol-type', '', null).some((item) => item.value === 'replay')"
        ),
        "true"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "GallerySearchCore.chipText('league_of_legends::lol-type', 'replay')"
        ),
        "LoL Type: Replay"
    );
    assert_eq!(
        eval_json(
            &mut ctx,
            "GallerySearchCore.matchingValues('league_of_legends::lol-type', '', ['aram', 'replay']).map((item) => item.value)"
        ),
        "[\"aram\",\"replay\"]"
    );
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.inspect('jinx').kind"), "\"query\"");
    assert_eq!(eval_json(&mut ctx, "GallerySearchCore.matchingFilters('jinx')"), "[]");
}

#[test]
fn cs2_stored_facets_register_without_manifest_match_case_insensitively_and_preserve_partial_prefix_freetext() {
    let mut ctx = context();
    let res = eval_json(
        &mut ctx,
        r#"(() => {
            const cs2Clip = {
                path: "C:/clips/mirage.mp4",
                plugin_summary: {
                    producer_id: "cs2",
                    game_key: "cs2",
                    game_name: "Counter-Strike 2",
                    card: { title: "Mirage", search_text: "de_mirage CT 3k" },
                    facets: [
                        { key: "map", label: "Map", value: "de_mirage", value_label: "Mirage" },
                        { key: "team", label: "Team", value: "CT", value_label: "CT" }
                    ]
                }
            };
            // Empty plugin catalog simulates an uninstalled plugin clip!
            GallerySearchCore.setRegistry(GallerySearchCore.buildRegistry([], [cs2Clip]));

            // Partial prefix ("ma" or "team") returns ONLY matching filters AND keeps remainder for free-text.
            const maInspect = GallerySearchCore.inspect("ma");
            const maFilters = GallerySearchCore.matchingFilters("ma").map((f) => f.key);
            const teamInspect = GallerySearchCore.inspect("team");
            const teamFilters = GallerySearchCore.matchingFilters("team").map((f) => f.key);

            // Case-insensitive value & label matching (`team: ct` matches `CT`, `map: mirage` matches `de_mirage`).
            const teamVals = GallerySearchCore.matchingValues("cs2::team", "ct").map((v) => v.value);
            const mapByLabel = GallerySearchCore.matchingValues("cs2::map", "mirage").map((v) => v.value);
            const mapByValue = GallerySearchCore.matchingValues("cs2::map", "de_mir").map((v) => v.value);

            const matchesCt = GallerySearchCore.clipMatchesFacet(cs2Clip, {
                producerId: "cs2",
                key: "team",
                value: "CT"
            });
            const matchesT = GallerySearchCore.clipMatchesFacet(cs2Clip, {
                producerId: "cs2",
                key: "team",
                value: "T"
            });
            const hay = GallerySearchCore.clipSearchHaystackExtras(cs2Clip);

            return {
                maKind: maInspect.kind,
                maRemainder: maInspect.remainder,
                maFilters,
                teamKind: teamInspect.kind,
                teamRemainder: teamInspect.remainder,
                teamFilters,
                teamVals,
                mapByLabel,
                mapByValue,
                matchesCt,
                matchesT,
                hayHasMirage: hay.toLowerCase().includes("mirage") && hay.toLowerCase().includes("3k")
            };
        })()"#,
    );
    assert_eq!(
        res,
        r#"{"maKind":"filters","maRemainder":"ma","maFilters":["map"],"teamKind":"filters","teamRemainder":"team","teamFilters":["team"],"teamVals":["CT"],"mapByLabel":["de_mirage"],"mapByValue":["de_mirage"],"matchesCt":true,"matchesT":false,"hayHasMirage":true}"#
    );
}

#[test]
fn deterministic_collision_resolution_stable_identity_mode_all_and_arrival_order() {
    let mut ctx = context();
    let res = eval_json(
        &mut ctx,
        &format!(
            r#"(() => {{
                const plugins = [
                    {LEAGUE_PLUGIN_JSON},
                    {CS2_PLUGIN_JSON},
                    {{
                        id: "game_a",
                        name: "Game A",
                        game_key: "game_a",
                        presentation: {{
                            search_facets: [{{
                                key: "mode",
                                prefixes: ["mode"],
                                chip_label: "Mode",
                                values: [
                                    {{ value: "all", label: "All Modes" }},
                                    {{ value: "ranked", label: "Ranked" }}
                                ]
                            }}]
                        }}
                    }},
                    {{
                        id: "game_b",
                        name: "Game B",
                        game_key: "game_b",
                        presentation: {{
                            search_facets: [{{
                                key: "mode",
                                prefixes: ["mode"],
                                chip_label: "Mode",
                                values: [{{ value: "ranked", label: "Ranked" }}]
                            }}]
                        }}
                    }}
                ];
                // Two historical producers sharing the SAME game_key ("game_b") AND same key ("mode"),
                // plus a sidecar attempting to spoof League's reserved "lol-type" key.
                const clips = [
                    {{
                        path: "C:/a.mp4",
                        plugin_summary: {{
                            producer_id: "game_a",
                            game_key: "game_a",
                            game_name: "Game A",
                            facets: [{{ key: "mode", label: "Mode", value: "all", value_label: "All Modes" }}]
                        }}
                    }},
                    {{
                        path: "C:/b1.mp4",
                        plugin_summary: {{
                            producer_id: "game_b",
                            game_key: "game_b",
                            game_name: "Game B",
                            facets: [{{ key: "mode", label: "Mode", value: "ranked", value_label: "Ranked" }}]
                        }}
                    }},
                    {{
                        path: "C:/b2.mp4",
                        plugin_summary: {{
                            producer_id: "game_b_legacy",
                            game_key: "game_b",
                            game_name: "Game B",
                            facets: [
                                {{ key: "mode", label: "Mode", value: "ranked", value_label: "Ranked" }},
                                {{ key: "lol-type", label: "Spoof", value: "aram", value_label: "ARAM" }}
                            ]
                        }}
                    }}
                ];

                // Arrival order 1: catalog first, then clips.
                const reg1 = GallerySearchCore.buildRegistry(plugins, clips);
                // Arrival order 2: clips first, then rebuild with catalog + clips.
                GallerySearchCore.setRegistry(GallerySearchCore.buildRegistry([], clips));
                const reg2 = GallerySearchCore.buildRegistry(plugins, clips);
                GallerySearchCore.setRegistry(reg2);

                const sameOrder = JSON.stringify(reg1.map((f) => [f.id, f.prefixes]))
                    === JSON.stringify(reg2.map((f) => [f.id, f.prefixes]));

                const modeA = GallerySearchCore.filterByKey("game_a::mode");
                const modeB = GallerySearchCore.filterByKey("game_b::mode");
                const modeBLegacy = GallerySearchCore.filterByKey("game_b_legacy::mode");

                // Value "all" must work cleanly without colliding with a no-filter sentinel!
                const modeAllMatchesA = GallerySearchCore.clipMatchesFacet(clips[0], {{
                    producerId: "game_a",
                    key: "mode",
                    value: "all"
                }});
                const modeAllMatchesB = GallerySearchCore.clipMatchesFacet(clips[1], {{
                    producerId: "game_a",
                    key: "mode",
                    value: "all"
                }});

                // Two filters sharing value "ranked" stay completely distinct in matching and pagination identity.
                const idB = GallerySearchCore.tokenIdentity({{ producerId: "game_b", key: "mode", value: "ranked" }});
                const idBLegacy = GallerySearchCore.tokenIdentity({{ producerId: "game_b_legacy", key: "mode", value: "ranked" }});
                const bMatchesB2 = GallerySearchCore.clipMatchesFacet(clips[2], {{
                    producerId: "game_b",
                    key: "mode",
                    value: "ranked"
                }});
                const spoofRegistered = Boolean(GallerySearchCore.filterByKey("game_b_legacy::lol-type"));
                const lolInspect = GallerySearchCore.inspect("loltype: aram");

                return {{
                    sameOrder,
                    prefixA: modeA && modeA.prefixes[0],
                    prefixB: modeB && modeB.prefixes[0],
                    prefixBLegacy: modeBLegacy && modeBLegacy.prefixes[0],
                    modeAllMatchesA,
                    modeAllMatchesB,
                    distinctIdentities: idB !== idBLegacy && idB.length > 0,
                    bMatchesB2,
                    spoofRegistered,
                    lolFilterId: lolInspect.filterId
                }};
            }})()"#
        ),
    );
    assert_eq!(
        res,
        r#"{"sameOrder":true,"prefixA":"mode","prefixB":"game_b mode","prefixBLegacy":"game_b_legacy mode","modeAllMatchesA":true,"modeAllMatchesB":false,"distinctIdentities":true,"bMatchesB2":false,"spoofRegistered":false,"lolFilterId":"league_of_legends::lol-type"}"#
    );
}

const QUICK_HELPERS: &str = r#"
const kindOf = (clip) => clip.kind;
const markerCount = (clip) => clip.markers || 0;
const clips = [
  { id: 'replay-fav-marked', kind: 'replay', favorite: true, markers: 3 },
  { id: 'replay-plain', kind: 'replay', favorite: false, markers: 0 },
  { id: 'session-fav', kind: 'session', favorite: true, markers: 0 },
  { id: 'session-marked', kind: 'session', favorite: false, markers: 5 },
  { id: 'trim-fav-marked', kind: 'trim', favorite: true, markers: 1 },
];
const pick = (state, extra = {}) => clips
  .filter((clip) => GallerySearchCore.clipPassesQuickFilters(clip, state, { kindOf, markerCount, ...extra }))
  .map((clip) => clip.id).join(',');
"#;

fn quick_context() -> Context {
    let mut ctx = context();
    eval(&mut ctx, QUICK_HELPERS);
    ctx
}

#[test]
fn quick_filters_default_to_showing_everything() {
    let mut ctx = quick_context();
    assert_eq!(
        eval(&mut ctx, "pick(GallerySearchCore.initialQuickFilters())"),
        "replay-fav-marked,replay-plain,session-fav,session-marked,trim-fav-marked"
    );
}

#[test]
fn favorites_and_has_markers_combine_with_a_kind_instead_of_replacing_it() {
    let mut ctx = quick_context();
    assert_eq!(
        eval(&mut ctx, "pick({ kind: 'replay', favorite: true, marked: false })"),
        "replay-fav-marked"
    );
    assert_eq!(
        eval(&mut ctx, "pick({ kind: 'session', favorite: false, marked: true })"),
        "session-marked"
    );
    assert_eq!(
        eval(&mut ctx, "pick({ kind: 'all', favorite: true, marked: true })"),
        "replay-fav-marked,trim-fav-marked"
    );
    assert_eq!(eval(&mut ctx, "pick({ kind: 'trim', favorite: false, marked: false })"), "trim-fav-marked");
    assert_eq!(eval(&mut ctx, "pick({ kind: 'replay', favorite: false, marked: true })"), "replay-fav-marked");
    assert_eq!(eval(&mut ctx, "pick({ kind: 'session', favorite: true, marked: true })"), "");
}

#[test]
fn the_groups_kind_only_shows_clips_inside_a_group_and_still_honors_toggles() {
    let mut ctx = quick_context();
    assert_eq!(eval(&mut ctx, "pick({ kind: 'group', favorite: false, marked: false })"), "");
    assert_eq!(
        eval(&mut ctx, "pick({ kind: 'group', favorite: true, marked: false }, { inGroup: true })"),
        "replay-fav-marked,session-fav,trim-fav-marked"
    );
}

#[test]
fn chips_set_the_kind_but_toggle_favorites_and_markers_independently() {
    let mut ctx = quick_context();
    let steps = r#"
      let s = GallerySearchCore.initialQuickFilters();
      s = GallerySearchCore.applyQuickChip(s, 'favorite');
      s = GallerySearchCore.applyQuickChip(s, 'replay');
      s = GallerySearchCore.applyQuickChip(s, 'marked');
      const combined = JSON.stringify(s);
      s = GallerySearchCore.applyQuickChip(s, 'session');
      const switched = JSON.stringify(s);
      s = GallerySearchCore.applyQuickChip(s, 'favorite');
      const unfavorited = JSON.stringify(s);
      s = GallerySearchCore.applyQuickChip(s, 'all');
      [combined, switched, unfavorited, JSON.stringify(s)].join('\n');
    "#;
    assert_eq!(
        eval(&mut ctx, steps),
        [
            r#"{"kind":"replay","favorite":true,"marked":true}"#,
            r#"{"kind":"session","favorite":true,"marked":true}"#,
            r#"{"kind":"session","favorite":false,"marked":true}"#,
            r#"{"kind":"all","favorite":false,"marked":true}"#,
        ]
        .join("\n")
    );
    assert_eq!(
        eval(&mut ctx, "JSON.stringify(GallerySearchCore.applyQuickChip({ kind: 'trim', favorite: false, marked: false }, 'unknown'))"),
        r#"{"kind":"trim","favorite":false,"marked":false}"#
    );
}

#[test]
fn active_filters_are_named_for_the_empty_state() {
    let mut ctx = quick_context();
    assert_eq!(
        eval_json(
            &mut ctx,
            "GallerySearchCore.describeQuickFilters({ kind: 'replay', favorite: true, marked: true }, { search: 'mirage', token: 'Map: Mirage' })"
        ),
        r#"["Replays","Favorites","Has markers","Map: Mirage","“mirage”"]"#
    );
    assert_eq!(
        eval_json(&mut ctx, "GallerySearchCore.describeQuickFilters(GallerySearchCore.initialQuickFilters(), {})"),
        "[]"
    );
    assert_eq!(
        eval_json(&mut ctx, "GallerySearchCore.describeQuickFilters({ kind: 'group', favorite: false, marked: false }, { search: '  ' })"),
        r#"["Groups"]"#
    );
    assert_eq!(
        eval(&mut ctx, "GallerySearchCore.hasActiveQuickFilters({ kind: 'all', favorite: false, marked: true })"),
        "true"
    );
    assert_eq!(
        eval(&mut ctx, "GallerySearchCore.hasActiveQuickFilters(GallerySearchCore.initialQuickFilters())"),
        "false"
    );
}

#[test]
fn search_placeholder_stays_game_neutral_and_borrows_installed_facet_names() {
    let mut ctx = context();
    assert_eq!(eval(&mut ctx, "GallerySearchCore.searchPlaceholder()"), "Search clips, games…");
    eval(
        &mut ctx,
        &format!("GallerySearchCore.setRegistry(GallerySearchCore.buildRegistry([{CS2_PLUGIN_JSON}, {LEAGUE_PLUGIN_JSON}], []))"),
    );
    assert_eq!(
        eval(&mut ctx, "GallerySearchCore.searchPlaceholder()"),
        "Search clips, games, map, team…"
    );
}
