use boa_engine::{Context, Source};
use std::fs;
use std::path::Path;

fn context() -> Context {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/gallery-window-core.js");
    let source = fs::read_to_string(path).expect("read ui/gallery-window-core.js");
    let mut context = Context::default();
    context
        .eval(Source::from_bytes(&source))
        .expect("gallery-window-core.js evaluates without DOM or Tauri globals");
    context
}

fn path_comparison_context() -> Context {
    let mut context = Context::default();
    for name in [
        "presentation-core.js",
        "player-core.js",
        "gallery-window-core.js",
    ] {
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

fn eval(context: &mut Context, expression: &str) -> String {
    context
        .eval(Source::from_bytes(expression))
        .unwrap_or_else(|error| panic!("eval `{expression}`: {error}"))
        .to_string(context)
        .expect("stringify result")
        .to_std_string_escaped()
}

#[test]
fn library_count_counts_group_members_instead_of_group_cards() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "String(GalleryWindowCore.countLocalClips(
                [{kind: 'session'}, {kind: 'replay'}, {kind: 'trim'}],
                [{members: [{kind: 'session'}, {kind: 'replay'}]}]))",
        ),
        "5"
    );
}

#[test]
fn classic_script_explicitly_exports_the_module_global() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "String(globalThis.GalleryWindowCore === GalleryWindowCore)",
        ),
        "true"
    );
}

#[test]
fn clip_path_keys_match_windows_paths_without_collapsing_other_paths() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            r#"JSON.stringify([
              GalleryWindowCore.clipPathKey("C:\\Clips\\One.mp4"),
              GalleryWindowCore.clipPathKey("c:/clips/one.mp4"),
              GalleryWindowCore.clipPathKey("\\\\?\\C:\\CLIPS\\ONE.mp4"),
              GalleryWindowCore.clipPathKey("/clips/One.mp4"),
              GalleryWindowCore.clipPathKey("/clips/one.mp4")
            ])"#,
        ),
        r#"["windows:c:\\clips\\one.mp4","windows:c:\\clips\\one.mp4","windows:c:\\clips\\one.mp4","exact:/clips/One.mp4","exact:/clips/one.mp4"]"#
    );
}

#[test]
fn gallery_path_keys_stay_equivalent_to_player_path_matching() {
    let mut context = path_comparison_context();
    assert_eq!(
        eval(
            &mut context,
            r#"JSON.stringify([
              ["C:\\Clips\\One.mp4", "c:/clips/ONE.mp4", true],
              ["C:\\Clips\\One.mp4", "//?/C:/CLIPS/one.mp4", true],
              ["\\\\server\\share\\One.mp4", "//?/UNC/SERVER/SHARE/one.mp4", true],
              ["C:\\Clips\\One.mp4", "C:\\Clips\\Two.mp4", false],
              ["\\\\server\\share\\One.mp4", "\\\\server\\other\\One.mp4", false],
              ["/clips/One.mp4", "/clips/One.mp4", true],
              [" /clips/One.mp4 ", "/clips/One.mp4", true],
              ["/clips/One.mp4", "/clips/one.mp4", false],
              ["clips/one.mp4", "clips\\one.mp4", false],
              ["", "", false],
              ["   ", "", false],
              ["", "C:\\Clips\\One.mp4", false],
              ["   ", "/clips/One.mp4", false],
              ["C:\\clips\\one.mp4", "/clips/one.mp4", false],
              ["C:\\clips\\one.mp4", "\\\\server\\share\\one.mp4", false]
            ].filter(([left, right, expected]) => {
              const playerMatches = PlayerCore.sameClipPath(left, right);
              const leftKey = GalleryWindowCore.clipPathKey(left);
              const rightKey = GalleryWindowCore.clipPathKey(right);
              // Production omits empty keys from its Set, so two invalid
              // paths must not become equivalent merely because both map to "".
              const galleryMatches = Boolean(
                leftKey && rightKey && leftKey === rightKey
              );
              return playerMatches !== expected || galleryMatches !== expected;
            }))"#,
        ),
        "[]"
    );
}

#[test]
fn local_and_cloud_library_sizes_never_exceed_the_card_window() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "JSON.stringify([50, 500, 2000].map((count) => {\
               const items = Array.from({ length: count }, (_, id) => ({ id }));\
               let state = GalleryWindowCore.updateState(\
                 GalleryWindowCore.initialState(),\
                 { identity: `local:${count}`, total: count }\
               );\
               const local = GalleryWindowCore.windowItems(items, state);\
               state = GalleryWindowCore.updateState(\
                 state,\
                 { identity: `cloud:${count}`, total: count }\
               );\
               const cloud = GalleryWindowCore.windowItems(items, state);\
               return {\
                 count,\
                 localCards: local.items.length,\
                 localImages: local.items.length,\
                 cloudCards: cloud.items.length,\
                 cloudImages: cloud.items.length,\
                 pages: cloud.pageCount\
               };\
             }))",
        ),
        r#"[{"count":50,"localCards":50,"localImages":50,"cloudCards":50,"cloudImages":50,"pages":1},{"count":500,"localCards":60,"localImages":60,"cloudCards":60,"cloudImages":60,"pages":9},{"count":2000,"localCards":60,"localImages":60,"cloudCards":60,"cloudImages":60,"pages":34}]"#
    );
}

#[test]
fn grouped_windows_preserve_boundaries_and_full_group_counts() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const groups = [\
               { label: 'Today', clips: Array.from({ length: 40 }, (_, i) => `t${i}`) },\
               { label: 'Yesterday', clips: Array.from({ length: 50 }, (_, i) => `y${i}`) },\
               { label: 'Earlier', clips: Array.from({ length: 70 }, (_, i) => `e${i}`) }\
             ];\
             let state = GalleryWindowCore.updateState(\
               GalleryWindowCore.initialState(),\
               { identity: 'local:grouped', total: 160 }\
             );\
             const first = GalleryWindowCore.windowGroups(groups, state);\
             state = GalleryWindowCore.setPage(state, 1, 160);\
             const second = GalleryWindowCore.windowGroups(groups, state);\
             JSON.stringify({\
               first: first.groups.map((g) => [g.label, g.totalCount, g.startInGroup, g.items.length]),\
               second: second.groups.map((g) => [g.label, g.totalCount, g.startInGroup, g.items.length]),\
               bounded: first.groups.reduce((n, g) => n + g.items.length, 0) <= 60\
                 && second.groups.reduce((n, g) => n + g.items.length, 0) <= 60\
             })",
        ),
        r#"{"first":[["Today",40,0,40],["Yesterday",50,0,20]],"second":[["Yesterday",50,20,30],["Earlier",70,0,30]],"bounded":true}"#
    );
}

#[test]
fn filter_or_data_identity_changes_reset_the_page() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "let state = GalleryWindowCore.updateState(\
               GalleryWindowCore.initialState(),\
               { identity: 'local|all|a,b,c', total: 500 }\
             );\
             state = GalleryWindowCore.setPage(state, 7, 500);\
             const same = GalleryWindowCore.updateState(\
               state,\
               { identity: 'local|all|a,b,c', total: 470 }\
             );\
             const filtered = GalleryWindowCore.updateState(\
               same,\
               { identity: 'local|marked|a,c', total: 120 }\
             );\
             const changedData = GalleryWindowCore.updateState(\
               GalleryWindowCore.setPage(filtered, 1, 120),\
               { identity: 'local|marked|a,c,new', total: 121 }\
             );\
             JSON.stringify({ same: same.page, filtered: filtered.page, changedData: changedData.page })",
        ),
        r#"{"same":7,"filtered":0,"changedData":0}"#
    );
}

#[test]
fn empty_and_out_of_range_pages_are_safe() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "let state = GalleryWindowCore.updateState(\
               GalleryWindowCore.initialState(),\
               { identity: 'empty', total: 0 }\
             );\
             const empty = GalleryWindowCore.windowItems([], state);\
             state = GalleryWindowCore.setPage(state, 999, 61);\
             const last = GalleryWindowCore.windowItems(\
               Array.from({ length: 61 }, (_, i) => i),\
               state\
             );\
             JSON.stringify({\
               empty: [empty.page, empty.pageCount, empty.start, empty.end, empty.items.length],\
               last: [last.page, last.pageCount, last.start, last.end, last.items.length, last.hasNext]\
             })",
        ),
        r#"{"empty":[0,0,0,0,0],"last":[1,2,60,61,1,false]}"#
    );
}

#[test]
fn poster_cache_is_lru_bounded_including_unavailable_entries() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const cache = new Map();\
             for (let i = 0; i < 500; i += 1) {\
               GalleryWindowCore.cacheSet(\
                 cache,\
                 `poster-${i}`,\
                 i % 2 ? `asset://${i}` : 'unavailable',\
                 120\
               );\
             }\
             const touched = GalleryWindowCore.cacheGet(cache, 'poster-380');\
             const evicted = GalleryWindowCore.cacheSet(cache, 'poster-500', 'asset://500', 120);\
             JSON.stringify({\
               size: cache.size,\
               oldestGone: !cache.has('poster-0'),\
               nextEvicted: !cache.has('poster-381'),\
               touchedKept: cache.has('poster-380'),\
               touched,\
               evicted\
             })",
        ),
        r#"{"size":120,"oldestGone":true,"nextEvicted":true,"touchedKept":true,"touched":"unavailable","evicted":["poster-381"]}"#
    );
}

#[test]
fn only_a_missing_ffmpeg_runtime_requests_the_global_poster_warning() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            r#"JSON.stringify([
              "ffmpeg is not available for poster extraction",
              new Error("FFMPEG IS NOT AVAILABLE FOR POSTER EXTRACTION"),
              "ffmpeg poster failed: clip named ffmpeg is not available for poster extraction",
              "ffmpeg poster failed: corrupt input",
              "spawn ffmpeg poster: access denied",
              null
            ].map((error) => GalleryWindowCore.posterRuntimeUnavailable(error)))"#,
        ),
        "[true,true,false,false,false,false]"
    );
}

#[test]
fn a_windows_blocked_ffmpeg_is_its_own_poster_state() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            r#"JSON.stringify([
              "Windows blocked FFmpeg (Smart App Control or an App Control policy): STATUS_SYSTEM_INTEGRITY_POLICY_VIOLATION 0xC0E90002",
              new Error("windows blocked ffmpeg (x): y"),
              "ffmpeg is not available for poster extraction",
              "ffmpeg poster failed: clip named Windows blocked FFmpeg",
              null
            ].map((error) => [
              GalleryWindowCore.posterRuntimeBlocked(error),
              GalleryWindowCore.posterRuntimeUnavailable(error),
            ]))"#,
        ),
        "[[true,false],[true,false],[false,true],[false,false],[false,false]]"
    );
}

#[test]
fn selection_is_pruned_to_the_clips_that_still_match() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            r#"
            (() => {
              const key = GalleryWindowCore.clipPathKey;
              const selection = new Map([
                [key('C:/clips/a.mp4'), 'C:/clips/a.mp4'],
                [key('C:/clips/b.mp4'), 'C:/clips/b.mp4'],
              ]);
              // a.mp4 still matches (path spelled differently); b.mp4 was filtered out.
              const removed = GalleryWindowCore.pruneSelection(selection, [{ path: 'c:/CLIPS/a.mp4' }, { path: 'C:/clips/z.mp4' }]);
              return [removed, selection.size, selection.has(key('C:/clips/a.mp4'))].join(',');
            })()
            "#
        ),
        "1,1,true"
    );
    assert_eq!(eval(&mut ctx, "GalleryWindowCore.pruneSelection(new Map(), [])"), "0");
    assert_eq!(eval(&mut ctx, "GalleryWindowCore.pruneSelection(null, [])"), "0");
}

// The header counts clips (a group's members count individually) while the page
// window slices gallery cards (a group is one card). The visible pagination label
// therefore states only the page, and the range is named with its unit.
#[test]
fn page_label_shows_only_the_page_and_names_the_unit_of_the_range() {
    let mut ctx = context();
    let local = "GalleryWindowCore.pageLabel(GalleryWindowCore.pageInfo({ page: 0, pageSize: 60 }, 115), 'card')";
    assert_eq!(eval(&mut ctx, &format!("{local}.text")), "Page 1 of 2");
    assert_eq!(
        eval(&mut ctx, &format!("{local}.detail")),
        "Showing cards 1\u{2013}60 of 115 \u{b7} a group is one card"
    );
    let last = "GalleryWindowCore.pageLabel(GalleryWindowCore.pageInfo({ page: 1, pageSize: 60 }, 115), 'card')";
    assert_eq!(eval(&mut ctx, &format!("{last}.text")), "Page 2 of 2");
    assert_eq!(
        eval(&mut ctx, &format!("{last}.detail")),
        "Showing cards 61\u{2013}115 of 115 \u{b7} a group is one card"
    );
    // Cloud entries are plain clips, one per card: no group caveat.
    let cloud = "GalleryWindowCore.pageLabel(GalleryWindowCore.pageInfo({ page: 0, pageSize: 60 }, 130), 'clip')";
    assert_eq!(eval(&mut ctx, &format!("{cloud}.text")), "Page 1 of 3");
    assert_eq!(
        eval(&mut ctx, &format!("{cloud}.detail")),
        "Showing clips 1\u{2013}60 of 130"
    );
    // A single card or clip reads in the singular; no pages means no label.
    assert_eq!(
        eval(&mut ctx, "GalleryWindowCore.pageLabel(GalleryWindowCore.pageInfo({ page: 0, pageSize: 1 }, 2), 'clip').detail"),
        "Showing clip 1 of 2"
    );
    assert_eq!(
        eval(&mut ctx, "JSON.stringify(GalleryWindowCore.pageLabel(GalleryWindowCore.pageInfo({ page: 0, pageSize: 60 }, 0), 'card'))"),
        r#"{"text":"","detail":""}"#
    );
}
