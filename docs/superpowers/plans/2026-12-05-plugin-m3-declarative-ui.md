# Plugin System M3 — Declarative Host UI Contracts (League & osu! Parity) Plan

> **For agentic workers:** Follow plan-driven TDD — failing test first, then implement. Execute one slice per branch/PR into `develop`, keeping checkboxes unticked (repo convention). Run `CI=1 cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings` before every push.

**Goal:** Generalize all six host-rendered Clipline UI surfaces onto declarative contracts driven by plugin manifests and `plugin_data` v1, migrate League of Legends and osu! UI onto those contracts (keeping their hardened native Rust backends untouched), persist plugin-owned non-secret settings under `games.plugins.<id>.config`, introduce abstract `image_ref` resolution ahead of M4's local image proxy, and remove remaining hardcoded per-game UI branches.

**Architecture:** All UI remains host-owned vanilla HTML/CSS/JS inside `apps/clipline-app/ui/` (no plugin HTML/JS/CSS in the main WebView2). Pure DOM-free logic lives in `player-core.js` and `gallery-search-core.js` and is tested from Rust via `boa_engine`. Native Rust backends (`clipline-lol`, `osu_api.rs`, `osu_enrichment.rs`, `cs2_setup.rs`, `cs2_gsi.rs`) remain authoritative for I/O, secrets, and OS integration; declarative Settings tabs invoke named native Rust action handlers where needed.

**Source Spec:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (Section 5 — Declarative Host UI Contracts & Tray Lifecycle, M3).

**Prerequisites (all merged to `develop` at `ab41359b`):**
- M1 Sidecar Safety & Lossless Patching (PR #340)
- M2 Isolated Worker (`clipline-plugin-host.exe`), `plugin_data` v1, & CS2 End-to-End Pilot (PRs #341, #342, #343)

---

## Slice Breakdown

| Slice | Surface / Scope | Primary Files |
|---|---|---|
| **Slice 1** | Plugin config persistence (`games.plugins.<id>.config`), abstract `image_ref` resolver, & declarative UI manifest schema | `src/settings/games.rs`, `src/plugin_driver.rs`, `src/game_plugins.rs`, `ui/player-core.js`, `ui/settings.js` |
| **Slice 2** | **Slot 5:** Dynamic Gallery Search Facets (`GallerySearchCore` + `library-gallery.js`) | `ui/gallery-search-core.js`, `ui/library-gallery.js`, `src/game_plugins.rs`, `tests/gallery_search_core.rs` |
| **Slice 3** | **Slots 4 & 3:** Unified Gallery Cards & Timeline Overlays | `ui/player-core.js`, `ui/library-cards.js`, `ui/review-timeline.js`, `src/game_plugins.rs`, `tests/player_core.rs` |
| **Slice 4** | **Slots 1 & 2:** Unified Right Side Rail & Metadata Panel | `ui/library-rails.js`, `ui/player-core.js`, `ui/index.html`, `ui/styles.css`, `src/game_plugins.rs` |
| **Slice 5** | **Slot 6:** Declarative Settings Dialog Tabs & Native Rust Action Handlers | `ui/settings-game-plugins.js`, `ui/index.html`, `ui/styles.css`, `src/game_plugins.rs`, `src/app/settings_txn.rs` |
| **Slice 6** | Full League, osu!, CS2, Group Review, & Uninstalled-Clip Parity Suite + Dead Branch Removal | `tests/ui_contract.rs`, `tests/player_core.rs`, `tests/gallery_search_core.rs`, `tests/library_groups.rs`, `handoff.md` |

---

## Slice 1 — Plugin Config Persistence (`games.plugins.<id>.config`) & Abstract `image_ref`

**Objective:** Give every plugin persisted non-secret config storage that survives whole-object settings saves and reaches worker plugins at init time, plus a single `image_ref` resolution chokepoint so M4 can swap in `http://clipline-img.localhost` without modifying any UI surface.

### Task 1.1: Persist `games.plugins.<id>.config` in Rust & pass to worker init
- [ ] **Red:** Add unit tests in `apps/clipline-app/src/settings/tests.rs` asserting:
  - `GamePluginSettings` deserializes missing `config` as empty `BTreeMap` and omits empty `config` on serialize (zero diff on existing `settings.json`).
  - Non-empty `games.plugins.<id>.config` (booleans, strings, numbers, arrays) round-trips losslessly through `AppSettings` JSON serialization and `merge_settings_save`.
  - Unknown/corrupt plugin config values never fail `AppSettings` load.
- [ ] **Red:** Add unit test in `apps/clipline-app/src/plugin_driver/tests.rs` asserting `PluginSessionController` serializes `games.plugins.<id>.config` into `PluginSessionSpec.settings_json` (instead of hardcoded `"{}"`).
- [ ] **Green:** Add `#[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub config: BTreeMap<String, serde_json::Value>` to `GamePluginSettings` in `apps/clipline-app/src/settings/games.rs`.
- [ ] **Green:** Forward the active plugin's `config` JSON from `ServiceOptions` into `PluginSessionController::start_for_active_game` → `PluginSessionSpec.settings_json` in `apps/clipline-app/src/plugin_driver.rs`.
- [ ] **Green:** Mirror `config` preservation in `apps/clipline-app/ui/settings.js` (`defaultGamePluginSettings`, `normalizeGamePluginSettings`, and `settingsWithGamePluginDefaults`).

### Task 1.2: Abstract `image_ref` resolver in `player-core.js`
- [ ] **Red:** Add Boa tests in `apps/clipline-app/tests/player_core.rs` for `PlayerCore.resolveImageRef(ref, options)`:
  - Resolves `assets/...` local UI paths safely (rejecting `..`, backslashes, query/fragment injection, and non-image extensions).
  - Resolves validated `data:image/png;base64,...` and `data:image/webp;base64,...` URLs (rejecting `data:image/svg+xml` and `data:image/jpeg` when disallowed).
  - Resolves `https://` URLs only when their origin is allowed (`options.allowedOrigins` or `data_dragon` host), returning `""` on untrusted schemes (`javascript:`, `http:`, `file:`, raw `asset:` not yet resolved by host).
  - Supports an optional `options.proxyUrl` hook so M4 can route remote URLs through `http://clipline-img.localhost` in one place.
- [ ] **Green:** Implement `resolveImageRef` in `apps/clipline-app/ui/player-core.js` and route `safePluginImageUrl`, `safeMarkerImage`, and Data Dragon portrait/spell/item URL builders through it.

### Task 1.3: Verify Slice 1 gates
- [ ] Run `CI=1 cargo test --workspace` and `cargo clean -p clipline-app && cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 2 — Slot 5: Dynamic Gallery Search Facets

**Objective:** Replace hardcoded `LOL_TYPE` in `gallery-search-core.js` and the hardcoded `league_of_legends` queue check in `library-gallery.js:387` with a manifest + stored-clip facet registry that supports League (`lol type:` / `loltype:`), CS2 (`map:`, `team:`), and any future or uninstalled plugin cleanly.

### Task 2.1: Declare search facets on manifests & normalize clip facets
- [ ] **Red:** Add tests in `apps/clipline-app/src/game_plugins/tests.rs` verifying League's manifest declares its `lol-type` search facet (with `prefixes: ["lol type", "loltype"]`, `chip_label: "LoL Type"`, `hint`, and all 9 queue values including `replay` and `unknown`) and CS2's manifest / `plugin_summary.facets` expose `map` and `team` facets.
- [ ] **Green:** Add `search_facets` to `LEAGUE_PROFILE_MANIFEST_JSON` in `apps/clipline-app/src/game_plugins.rs` (and optional `search_facets` on `WorkerPluginManifest` / bundled CS2 manifest).

### Task 2.2: Dynamic `GallerySearchCore.buildRegistry(plugins, clips)` & deterministic collision handling
- [ ] **Red:** Expand `apps/clipline-app/tests/gallery_search_core.rs` with tests asserting:
  - Existing League `lol type:` / `loltype:` prefix, autocomplete, `presentValues`, `replay`, and `chipText` tests remain 100% green.
  - CS2 stored `plugin_summary.facets` (`map: de_mirage` / `Mirage`, `team: CT`) dynamically register `map:` and `team:` filters even when no CS2 manifest facet list is present (covers uninstalled plugins!).
  - When two plugins declare the same short prefix (e.g. `mode`), deterministic collision resolution preserves the first plugin by registry order (then lexicographical plugin ID) and qualifies the colliding filter with `<game_key> <prefix>:` (e.g. `cs2 mode:`), never dropping either filter.
  - `GallerySearchCore.clipMatchesFacet(clip, filterKey, value)` matches both League legacy `clip.game.queue.category` and generic `clip.plugin_summary.facets`.
- [ ] **Green:** Generalize `apps/clipline-app/ui/gallery-search-core.js` with `buildRegistry(plugins, clips)`, `setRegistry(registry)`, and `clipMatchesFacet(clip, filterKey, value)`, while keeping `LOL_TYPE` as the default fallback registry when no plugins are loaded yet.

### Task 2.3: Wire `library-gallery.js` onto generic facet filtering
- [ ] **Red:** Add contract tests in `apps/clipline-app/tests/ui_contract.rs` asserting `library-gallery.js` no longer hardcodes `c.game.id === "league_of_legends"` or `leagueGameTypePresent` for facet filtering, and instead delegates to `GallerySearchCore.clipMatchesFacet`.
- [ ] **Green:** Update `apps/clipline-app/ui/library-gallery.js` to rebuild the facet registry when `gamePlugins` or `clipsCache` updates, populate menu values from present clip facets, and filter via `GallerySearchCore.clipMatchesFacet` (including free-text search over `plugin_summary.card.search_text` and facet labels).

### Task 2.4: Verify Slice 2 gates
- [ ] Run `CI=1 cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 3 — Slots 4 & 3: Unified Gallery Cards & Timeline Overlays

**Objective:** Eliminate per-game League/osu! branching in gallery card rendering and eliminate hardcoded marker tables (`MARKER_TICK_VARS`, `MARKER_ICONS`, `MARKER_IMAGES`) in timeline rendering while preserving every League, osu!, CS2, and bookmark behavior.

### Task 3.1: Slot 4 — Unified Gallery Card contract (`PlayerCore.resolveGalleryCard`)
- [ ] **Red:** Add Boa tests in `apps/clipline-app/tests/player_core.rs` verifying `PlayerCore.resolveGalleryCard(clip, kind, fallbackTitle, presentation, options)` produces a single uniform `{ title, subtitle, stats, iconRef, iconLabel, searchText, partial }` output for:
  - League full-session & replay clips (KDA + CS/min title format + champion portrait `image_ref`).
  - osu! full-session clips (session summary title + play count subtitle + beatmap thumbnail fallback).
  - CS2 / generic `plugin_data` v1 clips from `clip.plugin_summary.card` (zero plugin execution on scroll).
  - Clips with game review disabled (`gameReviewEnabledForClip === false`) falling back cleanly to `fallbackTitle`.
- [ ] **Green:** Implement `resolveGalleryCard` in `apps/clipline-app/ui/player-core.js` (keeping `galleryCardPreview` as a thin compatibility wrapper if external tests invoke it) and update `apps/clipline-app/ui/library-cards.js` to render solely from the unified card object.

### Task 3.2: Slot 3 — Generic Timeline Overlays (Markers, Ticks, & Interval Blocks)
- [ ] **Red:** Add Boa + contract tests in `apps/clipline-app/tests/player_core.rs` and `apps/clipline-app/tests/ui_contract.rs` verifying:
  - `library-cards.js` resolves mini-timeline tick tint variables from `markerCategoryFor(marker, presentation)` → `MARKER_CATEGORY_TICK_VARS` (removing hardcoded `MARKER_TICK_VARS`).
  - `review-timeline.js` resolves marker mask images & fallback SVGs via `presentation.marker_kinds`, `PluginDataV1.kinds`, and generic glyph-name lookup (`PLUGIN_GLYPH_IMAGES` / `PLUGIN_GLYPH_ICONS` / category fallback), removing hardcoded League-specific `MARKER_IMAGES` / `MARKER_ICONS` tables (moving all League icon refs into `LEAGUE_PROFILE_MANIFEST_JSON`).
  - Bookmarks remain visible when game review is disabled; independent rail vs. timeline filter categories (`reviewMatchEventMarkers` vs `reviewTimelineMarkers`) remain intact; point seek lead-in (`MARKER_LEAD_S`) and interval blocks (`[t_start_s, t_end_s]`, active highlight, `estimated` badge) remain intact.
- [ ] **Green:** Move any remaining League icon paths (`FirstBlood`, `Multikill`, `Ace`, `HeraldKill`, `InhibKilled`, `FirstBrick`, `GameStart`, `MinionsSpawning`, `GameEnd`) to manifest glyph/category specs in `apps/clipline-app/src/game_plugins.rs`, remove `MARKER_TICK_VARS` from `library-cards.js`, and replace hardcoded `MARKER_IMAGES` / `MARKER_ICONS` in `review-timeline.js` with generic glyph/category resolution.

### Task 3.3: Verify Slice 3 gates
- [ ] Run `CI=1 cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 4 — Slots 1 & 2: Unified Right Side Rail & Metadata Panel

**Objective:** Merge `#game-event-rail` and `#game-play-rail` into one unified Review side rail (preserving Group Review top precedence and osu!/League parity) and move League's metadata panel onto the generic `MetadataGroup` contract (`portrait`, `icon_strip`, `stats`, `key_values`).

### Task 4.1: Slot 2 — Generic Metadata Panel (`MetadataGroup` adapter for League + `plugin_data` v1)
- [ ] **Red:** Add Boa tests in `apps/clipline-app/tests/player_core.rs` verifying `PlayerCore.resolveMetadataGroups(clip, presentation, options)` converts BOTH League's `player_summary` (champion `portrait`, summoner spells `icon_strip`, KDA `stats`, item build `icon_strip`) AND `plugin_data` v1's `metadata_groups` (+ `partial` notice) into the exact same normalized group list!
- [ ] **Red:** Add contract test in `apps/clipline-app/tests/ui_contract.rs` asserting `renderGameMetadataPanel` renders strictly generic group types (`portrait`, `icon_strip`, `stats`, `key_values`, `partial_notice`) with zero hardcoded `summoner_spells` or `item_build` type checks in `library-rails.js`, and always honors `gameReviewEnabledForClip(clip)`.
- [ ] **Green:** Implement `resolveMetadataGroups` in `apps/clipline-app/ui/player-core.js`, update `LEAGUE_PROFILE_MANIFEST_JSON` metadata panel descriptors, and simplify `renderGameMetadataPanel` in `apps/clipline-app/ui/library-rails.js`.

### Task 4.2: Slot 1 — Unified Right Side Rail (Event Rows + Interval Rows + Group Precedence)
- [ ] **Red:** Add Boa tests in `apps/clipline-app/tests/player_core.rs` for `PlayerCore.resolveReviewRail(clip, options)` returning one canonical rail model:
  - `mode: "group"` when `activeGroupName` is set (top precedence: game rail always yields to group mode, preserving drag/keyboard reorder and group context actions).
  - `mode: "events"` for point-event rails (League kill feed with duel/actor portraits + allegiance tint; CS2 Match events with human labels + badges + allegiance tint).
  - `mode: "intervals"` for interval rails (osu! Set plays with thumbnail, title, subtitle, badges, stats, click-to-seek, right-click export range, empty-state message; generic `plugin_data` v1 intervals when no event rows are present).
  - `mode: "none"` when disabled or empty.
- [ ] **Red:** Add contract tests in `apps/clipline-app/tests/ui_contract.rs` ensuring:
  - Group review playback, drag/keyboard reorder, and context actions pass every existing test untouched.
  - osu! play rail click hold (`osu_play_rail_click_holds_selected_play_during_seek`), thumbnail metadata rows (`osu_play_rail_uses_thumbnail_metadata_rows`), and right-click export range stay 100% green.
  - `.review-body` remains single-rail (zero dual-rail grid wrap bugs).
- [ ] **Green:** Consolidate `#game-event-rail` and `#game-play-rail` rendering in `apps/clipline-app/ui/library-rails.js` (and `index.html` / `styles.css`) onto the unified `#review-side-rail` (preserving existing DOM IDs/data attributes where `ui_contract.rs` requires them or updating contract tests deliberately alongside parity assertions).

### Task 4.3: Verify Slice 4 gates
- [ ] Run `CI=1 cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 5 — Slot 6: Declarative Settings Dialog Tabs & Native Rust Action Handlers

**Objective:** Drive plugin Settings dialog tabs from declarative tab/control descriptors backed by native Rust action handlers and `games.plugins.<id>.config`, removing hardcoded `osu_account`, `osu_plays`, `cs2_gsi` tab wiring, and `if (plugin.id === "league_of_legends")` branches from `settings-game-plugins.js` while preserving 100% of osu! OAuth and CS2 GSI safety workflows.

### Task 5.1: Declarative Settings Tab & Control Schema
- [ ] **Red:** Add manifest validation tests in `apps/clipline-app/src/game_plugins/tests.rs` verifying declarative `settings_tabs` descriptors support control types:
  - `toggle` (boolean bound to `review.*`, `config.*`, or native binding)
  - `checkbox_group` (grouped booleans with optional section headers — covers League Match events, Timeline markers, and Record game types)
  - `text` / `secret` (bound to native Rust credential handler; blank secret never overwrites stored credential)
  - `select` (enumerated choices bound to `config.*` or native binding)
  - `info_list` (static or dynamic status/hint items — covers osu! Plays notes & CS2 detected folder location)
  - `action_button` (invokes a named native Rust action handler, with optional confirmation step — covers osu! Test connection / Clear credentials and CS2 Install / Reinstall / Choose folder / Rebind / Remove)
  - `help_link` (validated `https://`-only link opened on explicit click — covers osu! OAuth guide)
- [ ] **Green:** Add `settings_tabs` validation to `GameProfileManifest` and `WorkerPluginManifest` in `apps/clipline-app/src/game_plugins.rs`, and declare `settings_tabs` on League, osu!, and CS2 manifests.

### Task 5.2: Declarative Settings Renderer + Native Action Bridge
- [ ] **Red:** Add contract tests in `apps/clipline-app/tests/ui_contract.rs` verifying:
  - Dynamic tab bar renders tabs from `plugin.presentation.settings_tabs` (not a hardcoded `GAME_PLUGIN_SETTINGS_TAB_DEFINITIONS` switch).
  - **osu! parity preserved before deleting the specialized form:** save-before-test, blank-secret retention, backend-owned field preservation (`client_id`, `user`, `credential_target`, `last_connected_username`), and stale-response cancellation (`osuStatusGeneration`) all pass every existing `osu_account_settings_*` test!
  - **CS2 parity preserved:** two-phase `cs2_gsi_plan_install` → explicit confirmation dialog showing exact `cfg_path` → `cs2_gsi_install(confirmed)`, `Detected CS2 folder location:`, seeded `cs2_gsi_browse_folder`, port-conflict `cs2_gsi_rebind`, running-CS2 restart notice, and enable-triggered setup flow all pass!
  - **League parity preserved:** independent `match_events` / `timeline_markers` review toggles, master `Show League match details` toggle, and `Record game types` checkboxes all pass!
  - Generic `config.*` controls read/write `gamePluginSettings[plugin.id].config` and participate in unsaved-change indicators (`syncSettingsChangeIndicators`).
- [ ] **Green:** Implement the declarative tab/control renderer + native action registry in `apps/clipline-app/ui/settings-game-plugins.js` and `apps/clipline-app/ui/index.html`.
- [ ] **Green:** Once all existing osu!, League, and CS2 settings tests pass against the declarative renderer, remove the legacy specialized `renderOsuAccountSettingsTab`, `renderOsuPlaysSettingsTab`, `renderCs2GsiSettingsTab` tab-switch hardcoding, and `if (plugin.id === "league_of_legends")` branches.

### Task 5.3: Verify Slice 5 gates
- [ ] Run `CI=1 cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 6 — Full Parity Verification Suite & Hardcoded Branch Audit

**Objective:** Prove complete League, osu!, CS2, Group Review, Tray Lifecycle, and Uninstalled-Clip parity against every M3 exit gate in the spec, and pin zero regressions with automated contract tests.

### Task 6.1: End-to-end parity & regression audit
- [ ] **Red/Verify:** Add a comprehensive M3 parity test suite in `apps/clipline-app/tests/player_core.rs`, `apps/clipline-app/tests/gallery_search_core.rs`, `apps/clipline-app/tests/library_groups.rs`, and `apps/clipline-app/tests/ui_contract.rs` covering every M3 exit criterion:
  - League kill feed, assisted kill, duel portraits, summoner spells & item build icon strips, `lol type:` / `loltype:` search, replay/unknown gate.
  - osu! title fallback + API plays, interval blocks + export range, save-before-test, blank secret retention, stale-response cancellation.
  - Group review precedence over game rail, drag/keyboard reorder, Most markers sorting across mixed native + plugin clips.
  - CS2 `map:` / `team:` search facets, `round_start` markers + sublabel, enable-triggered Setup, and tray WebView2 destroy/recreate status replay.
  - Uninstalled standalone clip review & search (resolves game attribution, card, metadata, markers, intervals, and facets with no active plugin manifest).
  - Hardcoded-branch guard asserting no remaining `plugin.id === "league_of_legends"`, `plugin.id === "osu"`, `LOL_TYPE`, `MARKER_TICK_VARS`, `summoner_spells`, or `item_build` branches in the generic UI renderers.

### Task 6.2: Final M3 verification & handoff
- [ ] Run `CI=1 cargo test --workspace` (must be 100% green).
- [ ] Run fresh-cache `cargo clean -p clipline-app && cargo clippy --workspace --all-targets -- -D warnings` (zero warnings).
- [ ] Rebuild and visually test League, osu!, CS2 (including mock clip), Group Review, and Settings in the live desktop app.
- [ ] Update `handoff.md` with M3 completion summary and open/merge final M3 PR into `develop`.
