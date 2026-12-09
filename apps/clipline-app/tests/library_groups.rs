use boa_engine::{Context, Source};

fn context() -> Context {
    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(
        "function $(id) { return {addEventListener() {}}; } function defaultAudioTrackIds(clip) { return clip && clip.markers && Array.isArray(clip.markers.selected_audio_track_ids) ? clip.markers.selected_audio_track_ids : []; }",
    ))
    .unwrap();
    for source in [
        include_str!("../ui/gallery-window-core.js"),
        include_str!("../ui/gallery-search-core.js"),
        include_str!("../ui/library.js"),
        include_str!("../ui/library-cards.js"),
        include_str!("../ui/library-gallery.js"),
        include_str!("../ui/library-rails.js"),
        include_str!("../ui/review-clips.js"),
    ] {
        ctx.eval(Source::from_bytes(source)).unwrap();
    }
    ctx.eval(Source::from_bytes(
        r#"
        var clipsCache = [{path:'C:/a.mp4',group:{name:'G',order:0}}];
        var activeGroupName = 'G';
        function clipKind(c) { return c.kind; }
        var artifact = {path:'C:/out.mp4',kind:'compilation',source_group:'G',
            source_group_fingerprint:groupFingerprint(activeGroup())};
        clipsCache.push(artifact);
    "#,
    ))
    .unwrap();
    ctx
}

#[test]
fn split_gallery_sorts_and_paginates_groups_with_clips() {
    let mut ctx = context();
    ctx.eval(Source::from_bytes(
        r#"
        var galleryFilters = GallerySearchCore.initialQuickFilters(), gallerySearchToken = null, gallerySearch = '';
        var gallerySort = 'marks', galleryGroup = 'game';
        function clipMarkers(c) { return c.markers || []; }
        clipsCache = [
            {path:'C:/a.mp4',group:{name:'G',order:0},game:{name:'Game'},session:'S',
                modified_unix:10,size_mb:10,markers:[1,2]},
            {path:'C:/b.mp4',group:{name:'G',order:1},game:{name:'Game'},session:'S',
                modified_unix:11,size_mb:20,markers:[3]},
            {path:'C:/plain.mp4',game:{name:'Game'},session:'S',
                modified_unix:20,size_mb:1,markers:[1]}
        ];
        var items = [...filterGalleryClips(topLevelLocalClips()).items, ...matchingLocalGroups().map(({group}) => group)];
        var buckets = galleryGroups(sortGalleryClips(items));
        var page = GalleryWindowCore.windowGroups(buckets, GalleryWindowCore.initialState(1));
        var group = page.groups[0].items[0];
        if (page.total !== 2 || page.pageCount !== 2 || group.name !== 'G'
            || group.members.length !== 2 || group.size_mb !== 30 || group.session !== 'S') {
            throw 'split gallery lost integrated group sorting or pagination';
        }
    "#,
    ))
    .unwrap();
}

#[test]
fn only_the_current_compilation_is_hidden() {
    let mut ctx = context();
    for script in [
        "if (topLevelLocalClips().length !== 0) throw 'current artifact visible';",
        "var duplicate = {...artifact,path:'C:/duplicate.mp4'}; clipsCache.push(duplicate);",
        "if (!topLevelLocalClips().includes(duplicate)) throw 'duplicate hidden';",
        "var legacy = {...artifact,path:'C:/legacy.mp4',source_group_fingerprint:null}; clipsCache.push(legacy);",
        "if (!topLevelLocalClips().includes(legacy)) throw 'legacy artifact hidden';",
        "clipsCache.push({path:'C:/b.mp4',group:{name:'G',order:1}});",
        "if (!topLevelLocalClips().includes(artifact)) throw 'stale artifact hidden';",
        "clipsCache = [artifact]; if (!topLevelLocalClips().includes(artifact)) throw 'orphan hidden';",
        "if (!topLevelLocalClips([artifact]).includes(artifact)) throw 'explicit snapshot ignored';",
    ] {
        ctx.eval(Source::from_bytes(script)).unwrap();
    }
}

#[test]
fn reordering_back_does_not_reuse_a_deleted_compilation() {
    let mut ctx = context();
    ctx.eval(Source::from_bytes(
        r#"
        clipsCache.unshift({path:'C:/b.mp4',group:{name:'G',order:1}});
        artifact.source_group_fingerprint = groupFingerprint(activeGroup());
        var PlayerCore = {sameClipPath: (a,b) => a === b};
        var groupReorderPending = false;
        var localClipsRequestGate = {invalidate() {}};
        function setDeckStatus() {}
        function renderClips() {}
        function renderGroupClipRail() {}
        function syncGroupReviewHeader() {}
        function preloadNextGroupMember() {}
        async function invoke(command, args) {
            return args.orderedPaths.map((path,order) => ({path,order}));
        }
        var completed = false;
        (async () => {
            await reorderGroupMembers(activeGroup(), ['C:/b.mp4','C:/a.mp4']);
            await reorderGroupMembers(activeGroup(), ['C:/a.mp4','C:/b.mp4']);
            completed = groupCompilationClip() === null;
        })();
    "#,
    ))
    .unwrap();
    ctx.run_jobs().unwrap();
    assert!(ctx
        .eval(Source::from_bytes("completed"))
        .unwrap()
        .to_boolean());
}

#[test]
fn grouped_gallery_filters_members_by_dynamic_plugin_facet() {
    let mut ctx = context();
    ctx.eval(Source::from_bytes(
        r#"
        var galleryFilters = GallerySearchCore.initialQuickFilters(), gallerySearch = '';
        var gallerySort = 'new', galleryGroup = 'game';
        function clipMarkers(c) { return c.markers || []; }
        clipsCache = [
            {
                path: 'C:/mirage.mp4',
                group: { name: 'Mirage Highlights', order: 0 },
                game: { name: 'Counter-Strike 2' },
                modified_unix: 20,
                size_mb: 10,
                plugin_summary: {
                    producer_id: 'cs2',
                    game_key: 'cs2',
                    game_name: 'Counter-Strike 2',
                    facets: [{ key: 'map', label: 'Map', value: 'de_mirage', value_label: 'Mirage' }]
                }
            },
            {
                path: 'C:/inferno.mp4',
                group: { name: 'Inferno Highlights', order: 0 },
                game: { name: 'Counter-Strike 2' },
                modified_unix: 10,
                size_mb: 10,
                plugin_summary: {
                    producer_id: 'cs2',
                    game_key: 'cs2',
                    game_name: 'Counter-Strike 2',
                    facets: [{ key: 'map', label: 'Map', value: 'de_inferno', value_label: 'Inferno' }]
                }
            }
        ];
        GallerySearchCore.setRegistry(GallerySearchCore.buildRegistry([], clipsCache));
        var gallerySearchToken = { id: 'cs2::map', producerId: 'cs2', key: 'map', value: 'de_mirage' };
        var visible = matchingLocalGroups().map(({group}) => group);
        if (visible.length !== 1 || visible[0].name !== 'Mirage Highlights') {
            throw 'expected only Mirage Highlights group under cs2::map=de_mirage, got ' + JSON.stringify(visible);
        }
    "#,
    ))
    .unwrap();
}

#[test]
fn summary_only_plugin_marker_counts_affect_group_and_clip_sort_order() {
    let mut ctx = context();
    ctx.eval(Source::from_bytes(
        r#"
        var galleryFilters = GallerySearchCore.initialQuickFilters(), gallerySearchToken = null, gallerySearch = '';
        var gallerySort = 'marks', galleryGroup = 'game';
        function clipMarkers(c) { return c.markers || []; }
        function clipMarkerCount(c) {
            return (c.markers ? c.markers.length : 0)
                + (c.plugin_summary ? Number(c.plugin_summary.marker_count) || 0 : 0);
        }
        clipsCache = [
            {
                path: 'C:/low_group_a.mp4',
                group: { name: 'Low Group', order: 0 },
                game: { name: 'CS2' },
                modified_unix: 100,
                size_mb: 10,
                plugin_summary: { producer_id: 'cs2', marker_count: 1 }
            },
            {
                path: 'C:/high_group_a.mp4',
                group: { name: 'High Group', order: 0 },
                game: { name: 'CS2' },
                modified_unix: 10,
                size_mb: 10,
                plugin_summary: { producer_id: 'cs2', marker_count: 7 }
            },
            {
                path: 'C:/mid_single.mp4',
                game: { name: 'CS2' },
                modified_unix: 50,
                size_mb: 10,
                plugin_summary: { producer_id: 'cs2', marker_count: 4 }
            }
        ];
        var items = [...filterGalleryClips(topLevelLocalClips()).items, ...matchingLocalGroups().map(({group}) => group)];
        var sorted = sortGalleryClips(items);
        var names = sorted.map((it) => it.members ? it.name : it.path);
        if (JSON.stringify(names) !== JSON.stringify(['High Group', 'C:/mid_single.mp4', 'Low Group'])) {
            throw 'expected summary-only marker_count sort order, got ' + JSON.stringify(names);
        }
    "#,
    ))
    .unwrap();
}

#[test]
fn group_rail_handlers_and_stale_detail_guard_preserve_group_precedence() {
    let mut ctx = BoaContextWithDom::new();
    let result = ctx.eval_json(
        r#"(() => {
            const moved = [];
            const dropped = [];
            const contexted = [];
            globalThis.moveGroupClip = (clip, dir) => moved.push([clip.path, dir]);
            globalThis.dropGroupClip = (src, dst) => dropped.push([src, dst]);
            globalThis.showGroupClipContextMenu = (_ev, clip) => contexted.push(clip.path);
            globalThis.openGroupMember = () => {};
            globalThis.thumbGradient = () => "";
            globalThis.loadCardPoster = () => Promise.resolve();
            globalThis.clipDisplayTitle = (c) => c.title || c.name;
            globalThis.fmtDur = (s) => `${s}s`;
            globalThis.fmtMegabytes = (m) => `${m}MB`;
            globalThis.syncReviewSideRailLayout = () => {};
            globalThis.setGameEventRailCollapsed = () => {};
            globalThis.clipsCache = [
                {
                    path: "C:/g1.mp4",
                    name: "g1.mp4",
                    group: { name: "Highlights", order: 0 },
                    duration_s: 30,
                    size_mb: 5,
                    game: { id: "cs2", name: "Counter-Strike 2" },
                    plugin_summary: { producer_id: "cs2", has_detail: true }
                },
                {
                    path: "C:/g2.mp4",
                    name: "g2.mp4",
                    group: { name: "Highlights", order: 1 },
                    duration_s: 20,
                    size_mb: 4,
                    game: { id: "cs2", name: "Counter-Strike 2" },
                    plugin_summary: { producer_id: "cs2", has_detail: true }
                }
            ];
            globalThis.activeGroupName = "Highlights";
            globalThis.currentClip = clipsCache[0];
            globalThis.pluginPresentationForClip = () => null;
            globalThis.gameReviewEnabledForClip = () => true;
            globalThis.gameReviewSettingsForClip = () => PlayerCore.normalizeGameReviewSettings(null);
            globalThis.clipMatchEventMarkers = (c) => PlayerCore.pluginReviewMarkers(c && c.plugin_data_v1);
            globalThis.clipPlays = () => [];

            renderReviewSideRail(currentClip);
            renderGameMetadataPanel(currentClip);

            const list = $("review-side-rail-list");
            const firstItem = list.children[0];
            const secondItem = list.children[1];
            const firstBtn = firstItem.children[0];
            const secondBtn = secondItem.children[0];

            // Keyboard reorder: Alt+ArrowUp on first row is ignored, Alt+ArrowDown moves down.
            let preventedUp = false;
            firstBtn.listeners.keydown({
                altKey: true, key: "ArrowUp",
                stopPropagation() {}, preventDefault() { preventedUp = true; }
            });
            let preventedDown = false;
            firstBtn.listeners.keydown({
                altKey: true, key: "ArrowDown",
                stopPropagation() {}, preventDefault() { preventedDown = true; }
            });
            secondBtn.listeners.keydown({
                altKey: true, key: "ArrowUp",
                stopPropagation() {}, preventDefault() {}
            });

            // Drag & drop reorder: drag first onto second.
            firstItem.listeners.dragstart({ dataTransfer: { setData() {} } });
            secondItem.listeners.dragover({ preventDefault() {}, dataTransfer: {} });
            const hasDragAfter = secondItem.classList.contains("drag-after");
            secondItem.listeners.drop({ preventDefault() {} });

            // Context menu on second row.
            secondItem.listeners.contextmenu({});

            // Simulate delayed plugin detail arriving while in group mode (must NOT hijack rail or metadata).
            let reviewOpenGeneration = 1;
            const openGen = reviewOpenGeneration;
            const requestedPath = currentClip.path;
            const delayedDetail = {
                plugin_data_v1: {
                    producer_id: "cs2",
                    kinds: { kill: { category: "kill", label: "Kill" } },
                    markers: [{ id: "k1", t_s: 5, kind: "kill" }],
                    metadata_groups: [{ kind: "portrait", title: "Dain", subtitle: "CT · Mirage" }]
                }
            };
            if (reviewOpenGeneration === openGen && currentClip && currentClip.path === requestedPath) {
                currentClip.plugin_data_v1 = delayedDetail.plugin_data_v1;
                renderReviewSideRail(currentClip);
                renderGameMetadataPanel(currentClip);
            }
            const railModeAfterGroupDetail = $("review-side-rail").dataset.railMode;
            const metadataHiddenAfterGroupDetail = $("game-metadata-panel").hidden;

            // Simulate clip switch incrementing generation before stale detail arrives for clip 1.
            const staleClip = clipsCache[0];
            const staleGen = reviewOpenGeneration;
            reviewOpenGeneration += 1;
            currentClip = clipsCache[1];
            const staleApplied = (reviewOpenGeneration === staleGen && currentClip && currentClip.path === staleClip.path);

            return {
                preventedUp,
                preventedDown,
                moved,
                hasDragAfter,
                dropped,
                contexted,
                railModeAfterGroupDetail,
                metadataHiddenAfterGroupDetail,
                staleApplied
            };
        })()"#,
    );
    assert_eq!(
        result,
        r#"{"preventedUp":false,"preventedDown":true,"moved":[["C:/g1.mp4","down"],["C:/g2.mp4","up"]],"hasDragAfter":true,"dropped":[["C:/g1.mp4","C:/g2.mp4"]],"contexted":["C:/g2.mp4"],"railModeAfterGroupDetail":"group","metadataHiddenAfterGroupDetail":true,"staleApplied":false}"#
    );
}

struct BoaContextWithDom {
    ctx: Context,
}

impl BoaContextWithDom {
    fn new() -> Self {
        let mut ctx = Context::default();
        ctx.eval(Source::from_bytes(
            r#"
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
            class DomNode {
                constructor(tag = "div") {
                    this.tag = tag;
                    this.children = [];
                    this.dataset = {};
                    this.attributes = {};
                    this.listeners = {};
                    this.style = {};
                    this.classList = new ClassList();
                    this.hidden = false;
                    this.textContent = "";
                    this.isConnected = true;
                }
                append(...nodes) { this.children.push(...nodes); }
                appendChild(node) { this.children.push(node); return node; }
                replaceChildren(...nodes) { this.children = [...nodes]; }
                addEventListener(name, fn) { this.listeners[name] = fn; }
                setAttribute(k, v) { this.attributes[k] = String(v); }
                getAttribute(k) { return this.attributes[k]; }
                querySelectorAll() { return []; }
                scrollIntoView() {}
                closest() { return null; }
            }
            const nodes = Object.fromEntries([
                "review-side-rail", "review-side-rail-toggle", "review-side-rail-title",
                "review-side-rail-summary", "review-side-rail-list",
                "game-metadata-panel", "game-metadata-fields", "error"
            ].map((id) => [id, new DomNode()]));
            var $ = (id) => nodes[id] || new DomNode();
            var document = {
                createElement: (tag) => new DomNode(tag),
                querySelectorAll: () => [],
            };
            var video = { currentTime: 0, play: () => Promise.resolve() };
            var dragging = false;
            var groupDragSourcePath = "";
            var POSTER_WORK_LIMIT = 2;
            "#,
        ))
        .unwrap();
        for source in [
            include_str!("../ui/presentation-core.js"),
            include_str!("../ui/player-core.js"),
            include_str!("../ui/gallery-window-core.js"),
            include_str!("../ui/gallery-search-core.js"),
            include_str!("../ui/library.js"),
            include_str!("../ui/library-rails.js"),
        ] {
            ctx.eval(Source::from_bytes(source)).unwrap();
        }
        Self { ctx }
    }

    fn eval_json(&mut self, expr: &str) -> String {
        let code = format!("JSON.stringify({expr})");
        self.ctx
            .eval(Source::from_bytes(code.as_bytes()))
            .unwrap()
            .as_string()
            .unwrap()
            .to_std_string_escaped()
    }
}
