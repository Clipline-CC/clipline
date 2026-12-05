# Plugin System M3 — Declarative Host UI Contracts (League & osu! Parity) Plan

> **For agentic workers:** Follow plan-driven TDD — failing test first, then implement. Execute one slice per branch/PR into `develop`, keeping checkboxes unticked (repo convention). Before every push, run workspace tests and fresh-cache clippy:
> - PowerShell: `$env:CI = "1"; cargo test --workspace; cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`
> - Bash/CI: `CI=1 cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings`
>
> Both GitHub CI matrix jobs (`test (ubuntu-latest)` and `test (windows-latest)`) must be green per slice. Remember that Windows-gated app modules (`settings`, `game_plugins`, `plugin_driver`, `cs2_setup`) compile and test on Windows CI, while neutral crates and Boa/JS tests run on both OSes. **Release-order gate (`handoff.md`):** before cutting a Nightly or Stable release containing M2/M3 changes, publish a Stable release containing M1 first so Stable readers stay forward-compatible.

**Goal:** Generalize all six host-rendered Clipline UI surfaces onto declarative contracts driven by typed plugin manifests and `plugin_data` v1, migrate League of Legends and osu! UI onto those contracts (keeping their hardened native Rust backends and sidecars untouched), persist plugin-owned non-secret settings under `games.plugins.<id>.config`, keep the authoritative `image_ref` trust boundary in Rust with a hardened JS sink validator ahead of M4's local image proxy, and remove hardcoded per-game UI branches from the generic renderers.

**Architecture:** All UI remains host-owned vanilla HTML/CSS/JS inside `apps/clipline-app/ui/` (no plugin HTML/JS/CSS or raw SVG markup in the main WebView2). Pure DOM-free logic lives in `player-core.js` and `gallery-search-core.js` and is tested from Rust via `boa_engine`. Legacy League/osu! sidecar shapes are translated behind **one explicit host adapter boundary** in `player-core.js` so generic renderers never branch on game IDs or legacy field names. Native Rust backends (`clipline-lol`, `osu_api.rs`, `osu_enrichment.rs`, `cs2_setup.rs`, `cs2_gsi.rs`) remain authoritative for I/O, secrets, and OS integration; declarative Settings tabs invoke scoped, host-owned workflows and status providers.

**Source Spec:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (Section 5 — Declarative Host UI Contracts & Tray Lifecycle, M3).

**Prerequisites & M2 Entry-Gate Status (merged to `develop` at `ab41359b`):**
- M1 Sidecar Safety & Lossless Patching (PR #340)
- M2 Isolated Worker (`clipline-plugin-host.exe`), `plugin_data` v1, & CS2 End-to-End Pilot (PRs #341, #342, #343)
- *Entry-gate bookkeeping:* `handoff.md` records M2 installer size, worker RSS, fixture latency, and the paired 120-frame timing-pacer benchmark (`crates/clipline-plugin-host/tests/m2_benchmarks.rs`). Real WebView2 cold tray start, destroy/recreate during an active session, session-end while hidden, and offline interval-only review/search are verified in Slice 6's live WebView2 acceptance checklist.

**Key Repo Paths (verified against HEAD `ab41359b`):**
- Stored `plugin_data` v1 types: `crates/clipline-events/src/plugin_data.rs`
- Worker protocol & 2 MiB Init frame limit: `crates/clipline-plugin-protocol/src/messages.rs`, `crates/clipline-plugin-protocol/src/framing.rs`
- Bundled CS2 seed plugin: `apps/clipline-app/plugin-seeds/cs2/clipline-plugin.json` & `apps/clipline-app/plugin-seeds/cs2/transform.js`
- Rust settings, merge, and runtime wiring: `apps/clipline-app/src/settings/games.rs`, `src/settings/persistence.rs`, `src/app/settings_txn.rs`, `src/app/runtime_types.rs`, `src/app/runtime.rs`, `src/app/runtime_restart.rs`, `src/service.rs`, `src/plugin_driver.rs`
- Rust manifest catalog, assets, & library scan: `apps/clipline-app/src/game_plugins.rs`, `src/plugin_assets.rs`, `src/library/types.rs`, `src/library/scan.rs`, `src/cloud/upload_request.rs`
- UI cores & renderers: `apps/clipline-app/ui/{player-core.js,gallery-search-core.js,app-core.js,library.js,library-gallery.js,library-cards.js,library-rails.js,review-timeline.js,review-player.js,review-clips.js,settings.js,settings-game-plugins.js,main.js,index.html,styles.css}`

---

## Slice Breakdown

| Slice | Surface / Scope | Primary Files |
|---|---|---|
| **Slice 1** | Lenient `games.plugins.<id>.config` + Init delivery, typed declarative manifest schema (native + worker), & Rust/JS `image_ref` boundary | `src/settings/games.rs`, `src/app/settings_txn.rs`, `src/app/runtime.rs`, `src/plugin_driver.rs`, `src/game_plugins.rs`, `src/plugin_assets.rs`, `ui/player-core.js`, `ui/review-timeline.js`, `ui/settings.js`, `ui/settings-game-plugins.js` |
| **Slice 2** | **Slot 5:** Dynamic Gallery Search Facets, stable filter identity, & post-export summary projection | `ui/gallery-search-core.js`, `ui/library-gallery.js`, `ui/review-clips.js`, `src/game_plugins.rs`, `src/library/scan.rs`, `plugin-seeds/cs2/clipline-plugin.json`, `tests/gallery_search_core.rs` |
| **Slice 3** | **Slots 4 & 3:** Bounded `PluginClipSummary` ticks, Unified Gallery Cards (legacy host adapter), Generic Timeline Overlays, & shared interval end semantics | `src/library/types.rs`, `src/library/scan.rs`, `src/game_plugins.rs`, `ui/player-core.js`, `ui/library-cards.js`, `ui/review-timeline.js`, `tests/player_core.rs` |
| **Slice 4** | **Slots 1 & 2:** Unified Right Side Rail (`#review-side-rail`), Generic Metadata Panel, & producer-availability vs review-visibility split | `ui/player-core.js`, `ui/app-core.js`, `ui/library.js`, `ui/library-rails.js`, `ui/review-player.js`, `ui/main.js`, `ui/index.html`, `ui/styles.css`, `src/library/scan.rs`, `src/cloud/upload_request.rs` |
| **Slice 5** | **Slot 6:** Declarative Settings Dialog Tabs, status providers, & scoped host-owned workflows (osu!, CS2, League, `config.*`) | `src/game_plugins.rs`, `ui/settings-game-plugins.js`, `ui/settings.js`, `ui/main.js`, `ui/index.html`, `ui/styles.css` |
| **Slice 6** | Cross-surface regressions, dead-branch architecture audit, & real WebView2 + Tray Lifecycle verification | `tests/ui_contract.rs`, `tests/player_core.rs`, `tests/gallery_search_core.rs`, `tests/library_groups.rs`, `handoff.md` |

### `tests/ui_contract.rs` Pin-Migration Table

Several existing contract tests pin literal source strings or DOM IDs that Slices 2–5 intentionally delete or replace. **Rule:** never leave dead code behind just to keep old source-string pins green; in each slice, add behavioral tests through the new entry point *first*, then migrate the obsolete source-string pins in the same slice:

| Slice | Obsolete `tests/ui_contract.rs` pins to replace | Replacement behavioral coverage |
|---|---|---|
| **Slice 2** | `:7833-7840` (`leagueGameTypePresent` / `c.game.id === "league_of_legends"` search pins) | Behavioral facet matching & autocomplete tests via `GallerySearchCore` (League `lol type:`/`loltype:`, CS2 `map:`/`team:`, uninstalled facets, case-insensitive values, partial-prefix free-text) |
| **Slice 3** | `:2397` (legacy card helper pins), `:8265-8267` (`MARKER_IMAGES` / `MARKER_ICONS` pins) | Behavioral `resolveGalleryCard`, host glyph registry resolution, CSS-mask-free remote icon `<img>` fallback, and `PluginClipSummary` tick tint tests |
| **Slice 4** | `:1829-1832`, `:2444`, `:7355-7357`, `:8260`, `:8281` (split `#game-event-rail`/`#game-play-rail` & `summoner_spells`/`item_build` pins) | Unified `#review-side-rail` precedence/lifecycle tests, osu! typed span & range-export tests (`:3131-3143` preserved!), League duel/assist/filter tests, generic `MetadataGroup` tests |
| **Slice 5** | `:2301`, `:3092`, `:8161-8206` (static `osu_account`/`osu_plays`/`cs2_gsi` tab markup & specialized renderer pins) | Behavioral declarative tab rendering, `osuStatusGeneration` late-response cancellation, failed-save abort, CS2 confirm/decline `cs2_gsi_install` path, League top-level `settings.league` binding, and `config.*` dirty tracking |

---

## Slice 1 — Plugin Config Persistence, Typed Presentation Manifests, & Rust/JS `image_ref` Boundary

**Objective:** Give every plugin lenient, bounded non-secret config storage that survives whole-form saves and flows through recorder replacement into worker `Init`; define the typed, validated declarative presentation schema for both native and worker manifests (projected through `list_game_plugins`); and keep the authoritative `image_ref` trust boundary in Rust while hardening the JS sink validator and fixing cross-origin CSS masks.

### Task 1.1: Lenient `games.plugins.<id>.config` persistence, validation caps, merge safety, & recorder-replacement delivery
- [ ] **Red (`src/settings/tests.rs`):** Add unit tests asserting:
  - `GamePluginSettings` deserializes missing `config` as an empty `BTreeMap` and omits empty `config` on serialize (zero diff on existing `settings.json`).
  - **Lenient per-entry load recovery (types AND caps):** loading `AppSettings` through the production loader (`settings/persistence.rs:102-134`) with one plugin having a malformed `config` (`null`, string, array) **or** an over-cap `config` (exceeding key count, nesting depth, or byte ceiling) resets *only* that plugin's `config` to empty inside the per-entry deserializer — never failing `AppSettings::validate()` on load and never quarantining `settings.json` — while populated sibling settings (custom games, ignored Steam games, other plugins, and `cs2_gsi` port/token) survive intact.
  - **Save-path rejection & complete `Init`-frame fit check:** reject malformed/over-cap config edits (max keys, max nesting depth, max serialized JSON byte cap, non-finite numbers / integers outside JS safe-integer range) **on the save path** before persistence and before recorder retirement. Additionally verify against the real protocol encoder (`crates/clipline-plugin-protocol/src/messages.rs:243`, referencing quote-heavy fixture `:466`) that the **complete encoded `Init` frame** (escaped bundle + protocol envelope + `settings_json`) fits within the 2 MiB limit (`messages.rs:272`), with a boundary Red test where `Init` fits with empty config but exceeds 2 MiB after the edit and is rejected before persistence (or prove at bundle registration + save that `bundle + max_config + envelope` cannot exceed 2 MiB).
- [ ] **Red (`src/app/settings_txn.rs` tests):** Add unit tests beside private `merge_settings_save` (`:284`) asserting:
  - Editing a plugin's `config`, explicitly clearing a `config` key, and preserving an uncatalogued plugin's `config` all round-trip losslessly across the Settings Save boundary while newer backend-owned osu! (`client_id`, `user`, `credential_target`, `last_connected_username`) and CS2 (`cs2_gsi`) fields survive.
  - Submitting an over-cap or `Init`-overflowing `config` fails before persistence and before recorder retirement.
  - Untouched plugin `config` values survive whole-form saves from JS without precision corruption.
- [ ] **Red (`src/plugin_driver/tests.rs` + runtime replacement test):** Add tests asserting:
  - On a settings save from config A → config B, `options_for` reads the active producer's config from the **submitted `settings` argument** (not stale `inner.settings`, per `src/app/runtime_restart.rs:110`), carries it through `ServiceOptions` → `service.rs` → `PluginSessionController::start_for_active_game` → `PluginDriverConfig` → `PluginSessionSpec.settings_json`, delivers B in the worker's `Init` frame, and retains B across a worker respawn.
  - Document and test that config edits apply on recorder restart (since settings arrive at `Init` only).
- [ ] **Green (`src/settings/games.rs`, `src/app/settings_txn.rs`):** Add `config: BTreeMap<String, serde_json::Value>` to `GamePluginSettings` using a custom lenient per-field deserializer (matching `cs2_gsi`'s pattern at `settings/games.rs:209-211, 249-251`) that enforces key/depth/byte caps on load by dropping only the offending entry, `skip_serializing_if = "BTreeMap::is_empty"`, and explicit save-path validation (including complete encoded `Init`-frame fit check for registered worker plugins) before persisting or retiring the recorder.
- [ ] **Green (`src/app/runtime.rs`, `src/service.rs`, `src/plugin_driver.rs`):** Thread the submitted active-plugin config JSON through `ServiceOptions` and `PluginDriverConfig` (updating existing test constructors cleanly) into `PluginSessionSpec.settings_json`.
- [ ] **Green (`ui/settings.js`, `ui/settings-game-plugins.js`):** Preserve `config` in `defaultGamePluginSettings` / `normalizeGamePluginSettings` (`ui/settings.js`) and `settingsWithGamePluginDefaults` (`ui/settings-game-plugins.js:814`). (`stableSettingsSnapshot` at `settings.js:60-73` already sorts object keys so key order cannot trigger false dirty state.)

### Task 1.2: Typed, validated Declarative Presentation Schema (native + worker) & `list_game_plugins` projection
- [ ] **Red (`src/game_plugins/tests.rs`):** Add tests verifying:
  - Both `GameProfileManifest` and `WorkerPluginManifest` parse and validate a shared typed `PresentationManifest` struct (replacing untyped `Option<serde_json::Value>` on `GameProfileManifest` and replacing `presentation: None` in `WorkerPluginManifest::to_profile_manifest` at `game_plugins.rs:472-491`).
  - Serialized `list_game_plugins` output includes validated presentation descriptors for League, osu!, and bundled CS2 (even with an empty clip library).
  - Security validation rejects:
    - Raw SVG/HTML markup in marker icon/glyph fields.
    - Non-`https://` URLs in `help_link`.
    - `secret` controls bound to `config.*` (since `config` is plaintext and sent to worker JS).
    - Worker/third-party manifests referencing native workflow action IDs, native status providers, or another plugin's native bindings (only first-party/bundled integrations may reference allowlisted native workflows/bindings scoped strictly to their own plugin ID).
  - Reconcile `FirstBrick` category discrepancy (`info` in `game_plugins.rs:875` vs `structure` in `player-core.js:1032`) explicitly in the League manifest, and remove unused dead keys (`card.subtitle`, `play_rail.empty`).
  - **Golden parity test:** assert that the projected `PresentationManifest` JSON for League and osu! preserves every active key the UI reads today — explicitly including `data_dragon`, `marker_categories`, and the `gallery` wrapper (`summary`, `full_session_title`) — matching today's manifest JSON minus only the intentionally removed dead keys (`card.subtitle`, `play_rail.empty`).
- [ ] **Green (`src/game_plugins.rs`):** Define the typed `PresentationManifest` (covering `data_dragon`, `marker_categories`, `marker_kinds`, `gallery`, `card`, `metadata_panel`, `event_rail`, `play_rail`, `search_facets`, and `settings_tabs`), validate it at load/projection time, and project it cleanly for both native and worker profiles in `to_profile_manifest` and `GamePluginInfo`.

### Task 1.3: Preserve Rust `image_ref` trust boundary & harden JS sink validator
- [ ] **Red (`tests/player_core.rs` + `tests/ui_contract.rs` + `src/plugin_assets.rs`):** Add tests verifying:
  - Existing Rust `plugin_assets.rs:164-180` + `library/scan.rs:907` cross-producer rejection and `asset:` → data-URL resolution remain authoritative (M4's single proxy swap point).
  - `PlayerCore.resolveImageRef(ref, options)` acts as a **sink-typed validator/router** for host-sanitized refs and scoped native CDN builders (NOT a generic origin allowlist bypass):
    - Accepts validated local `assets/...` paths (rejecting `..`, backslashes, query/fragment injection, non-image extensions) and host-sanitized `data:image/png;base64,...` / `data:image/webp;base64,...` (rejecting `data:image/svg+xml`).
    - Rejects untrusted schemes (`javascript:`, `http:`, `file:`, unresolved `asset:`).
    - Routes **both** Data Dragon builders (champion/spell/item) AND **osu! beatmap covers** (`cover_url` + generated `assets.ppy.sh/.../list.jpg` at `player-core.js:699-705`) through `resolveImageRef` with a clean M4 `proxyUrl` hook so M4's CSP tightening will not break osu! covers.
    - Tightens `safePluginImageUrl` (`player-core.js:1521-1532`) so arbitrary unvalidated `https:` URLs cannot slip through unsanitized sinks.
  - Timeline markers with remote `https:` icons render via `<img>` (with `onerror` fallback to host glyph SVG/text) instead of CSS `mask-image` (`review-timeline.js:628-635`), preventing silent blank pins on cross-origin icons.
- [ ] **Green (`ui/player-core.js`, `ui/review-timeline.js`):** Implement `resolveImageRef`, route Data Dragon + osu! cover + plugin image sinks through it, fix the timeline remote-icon mask sink, and leave WebView2 CSP (`tauri.conf.json:26`) and asset-protocol scope untouched.

### Task 1.4: Verify Slice 1 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 2 — Slot 5: Dynamic Gallery Search Facets & Post-Export Summary Projection

**Objective:** Replace hardcoded `LOL_TYPE` in `gallery-search-core.js` and hardcoded League checks in `library-gallery.js` (`:99`, `:132`, `:392`) with a manifest + stored-clip facet registry backed by stable `{ producerId, key, value }` filter identity, while fixing prefix/case regressions and ensuring freshly exported trims carry `plugin_summary` immediately.

### Task 2.1: Declare search facets on manifests & unify scan/export facet projection
- [ ] **Red (`src/game_plugins/tests.rs`, `crates/clipline-plugin-runtime` tests, `src/library/scan.rs`):** Add tests verifying:
  - League manifest declares `lol-type` (`prefixes: ["lol type", "loltype"]`, `chip_label: "LoL Type"`, `hint`, 8 `LeagueQueueCategory` enum variants + UI `unknown` = 9 values).
  - Bundled CS2 manifest (`apps/clipline-app/plugin-seeds/cs2/clipline-plugin.json`) declares `map` and `team` search facets (so autocomplete works on an empty library), and `clipline-plugin-runtime` fixtures confirm `transform.js:164-180` emits matching runtime facets.
  - Stored sidecar facet keys are validated on scan/ingest and cannot claim reserved native prefixes (`lol type`, `loltype`).
  - Align writer vs gallery facet cap (remove the 32-writer vs 16-gallery mismatch in `library/scan.rs:3` / `crates/clipline-events/src/plugin_data.rs`).
  - Marker-inclusive trim exports (`ui/review-clips.js:31`) return/project the exact same `plugin_summary` as `list_clips` so newly exported clips are immediately searchable and openable before a rescan.
- [ ] **Green:** Add `search_facets` to `LEAGUE_PROFILE_MANIFEST_JSON` and `apps/clipline-app/plugin-seeds/cs2/clipline-plugin.json`, validate sidecar facet keys & align caps in `src/library/scan.rs`, and attach `plugin_summary` to exported clip payloads.

### Task 2.2: `GallerySearchCore.buildRegistry(plugins, clips)` with stable identity & regression fixes
- [ ] **Red (`tests/gallery_search_core.rs`):** Expand Boa tests (hydrating League fixtures from the shipped League manifest descriptor, plus a separate empty-catalog startup test — **removing `LOL_TYPE` in Slice 2** so there is no Slice 2 vs Slice 6 contradiction!) asserting:
  - League `lol type:` / `loltype:` prefixes, autocomplete, `presentValues`, `replay`, and `chipText` parity.
  - CS2 `map: de_mirage` (and display label `Mirage`) and `team: CT` register dynamically from stored `plugin_summary.facets` even when no CS2 manifest is loaded (uninstalled plugin fallback).
  - **Stable filter identity:** active filter stores `{ producerId, key, value }`; two filters sharing a value (or a valid `mode: all` value vs the no-filter sentinel) never collide; deterministic prefix disambiguation (manifest order, then lexicographical `producerId` -> qualified `<game_or_producer> <prefix>:`) does not shift depending on which clips happen to be loaded.
  - **Case-insensitive value matching:** `team: CT` matches lowercase query `team: ct`, and `map: Mirage` matches label or raw value.
  - **Partial-prefix free-text fix:** typing `"ma"` or `"team"` (without `:`) continues filtering free-text clip titles/haystack instead of suppressing search (`gallery-search-core.js:45`, `library-gallery.js:330`), and partial-prefix autocomplete only lists matching facets rather than every filter.
  - Single-facet-token syntax preserved; both catalog-before-clips and clips-before-catalog arrival orders work; grouped results and Cloud's plain-text search input keep working.
- [ ] **Green (`ui/gallery-search-core.js`):** Implement `buildRegistry(plugins, clips)`, `setRegistry(registry)`, `{ producerId, key, value }` filter state, case-insensitive matching, partial-prefix free-text preservation, and `clipMatchesFacet(clip, filter)`, deleting hardcoded `LOL_TYPE`.

### Task 2.3: Wire `library-gallery.js` & migrate Slice 2 contract pins
- [ ] **Red (`tests/ui_contract.rs`):** Replace obsolete pins at `:7833-7840` with behavioral tests verifying:
  - `library-gallery.js` delegates facet filtering, chip rendering, aria-labels, and pagination state (`:617`) to `GallerySearchCore` with zero hardcoded `league_of_legends` checks (`:99`, `:132`, `:392`).
  - Free-text search still includes League champion + queue label (`:398-400`) alongside `plugin_summary.card.search_text` and facet labels.
- [ ] **Green (`ui/library-gallery.js`, `ui/review-clips.js`):** Rebuild the facet registry whenever `gamePlugins` or `clipsCache` changes, persist full `{ producerId, key, value }` in pagination/filter state, and filter via `GallerySearchCore.clipMatchesFacet`.

### Task 2.4: Verify Slice 2 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 3 — Slots 4 & 3: Bounded Summary Ticks, Unified Gallery Cards, & Generic Timeline Overlays

**Objective:** Give gallery cards bounded plugin preview ticks on first scan and immediately after export; route legacy League/osu! sidecar shapes through one explicit host adapter into `PlayerCore.resolveGalleryCard`; and move timeline markers, ticks, and interval blocks onto generic manifest/glyph resolution with consistent `hasEnd` interval semantics.

### Task 3.1: Bounded preview ticks on `PluginClipSummary`
- [ ] **Red (`src/library/scan.rs`):** Add tests asserting:
  - `PluginClipSummary` (`src/library/types.rs:128-143`) carries bounded preview ticks (`t_s`, semantic `category`) so freshly scanned and freshly exported plugin clips draw tinted mini-timeline ticks on gallery cards before Review loads full detail.
  - Existing 1,800-marker IPC-size fixture (`library/scan.rs:825`) stays within budget, and full `marker_count` remains accurate for Library "Marked" filter and "Most markers" sort.
- [ ] **Green (`src/library/types.rs`, `src/library/scan.rs`):** Add bounded preview ticks to `PluginClipSummary` and populate them via the shared scan/export projection.

### Task 3.2: Slot 4 — Unified Gallery Card contract (`PlayerCore.resolveGalleryCard`) + explicit legacy host adapter
- [ ] **Red (`tests/player_core.rs`):** Add Boa tests verifying `PlayerCore.resolveGalleryCard(clip, kind, fallbackTitle, presentation, options)` (backed by one explicit legacy host adapter for native League/osu! sidecars) returns the complete shape consumed by `library-cards.js:351, 429, 465-479` — `{ title, titleSource, subtitle, stats, facets, summary, icon: { type, ref, label }, searchText, partial }` — matching shipped behavior:
  - **League:** full-session KDA + CS/min title (`player_core.rs:3685`), replay timestamp title + champion/KDA detail, champion portrait `image_ref`, clip duration from clip (no fabricated `result` field).
  - **osu!:** full-session `"N submitted plays"` + `"X pass · Y fail"` (`player_core.rs:2096`), filename stem for non-session export (beatmap covers remain on play rows, not fabricated on gallery cards).
  - **CS2 / `plugin_data` v1:** renders from `clip.plugin_summary.card` (zero plugin execution on scroll), plus partial/cardless trim fallback, user-edited title precedence, and `reviewEnabled === false` fallback to `fallbackTitle`.
- [ ] **Green (`ui/player-core.js`, `ui/library-cards.js`):** Extract the explicit legacy sidecar adapter in `player-core.js`, implement `resolveGalleryCard`, update `library-cards.js` to render solely from the unified card object, and migrate obsolete Slice 3 card pins (`tests/ui_contract.rs:2397`).

### Task 3.3: Slot 3 — Generic Timeline Overlays & shared interval end semantics
- [ ] **Red (`tests/player_core.rs`, `tests/ui_contract.rs`):** Add tests verifying:
  - `markerCategoryFor` is exported from `player-core.js` and `library-cards.js:412` tints mini-timeline ticks via `markerCategoryFor(m, presentation)` → `MARKER_CATEGORY_TICK_VARS` across both native markers and `plugin_summary.ticks` (deleting dead `MARKER_TICK_VARS`).
  - `review-timeline.js` resolves marker artwork via a host-owned glyph registry (`HOST_GLYPH_REGISTRY` / `PLUGIN_GLYPH_ICONS`, referenced by glyph name — never SVG markup in manifests) and validated `image_ref` (`assets/...` or `<img>` with glyph fallback for remote URLs), removing hardcoded League `MARKER_IMAGES` and `MARKER_ICONS` tables (moving all League icon/glyph refs into `LEAGUE_PROFILE_MANIFEST_JSON`).
  - Clearly distinguish `glyph` (host-owned icon registry name) from text labels/sublabels; keep CS2 `round_start` flag + allowlisted `Round <N>` sublabel (`14`) intact.
  - **Shared interval end semantics:**
    - Normalized plugin intervals carry explicit `hasEnd` (`Number.isFinite(t_end_s) && t_end_s > t_start_s`) so a stored `5–35s` interval highlights as active at `20s` (`player-core.js:853` vs `:1635`).
    - Open-ended intervals (`t_end_s == null`) stay point-anchored rather than clamping to clip duration (`:1637-1638`), so range export is offered only for positive, closed, exportable intervals (`:797-801`).
    - Timeline interval active highlighting still updates when the group or event rail has precedence (`library-rails.js:597`).
  - Bookmarks stay visible when game review is disabled; independent rail vs timeline filter categories and `MARKER_LEAD_S` stay intact.
- [ ] **Green (`src/game_plugins.rs`, `ui/player-core.js`, `ui/library-cards.js`, `ui/review-timeline.js`, `ui/library-rails.js`):** Populate League marker icon/glyph refs in `LEAGUE_PROFILE_MANIFEST_JSON`, delete `MARKER_TICK_VARS`, `MARKER_IMAGES`, and `MARKER_ICONS`, fix interval `hasEnd`/open-end/highlight behavior, and migrate obsolete Slice 3 pins (`tests/ui_contract.rs:8265-8267`).

### Task 3.4: Verify Slice 3 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 4 — Slots 1 & 2: Unified Right Side Rail, Metadata Panel, & Review-Visibility Split

**Objective:** Separate *uninstalled producer* from *review visibility disabled*, fix mixed-sidecar v1 precedence, move League's metadata panel onto canonical `MetadataGroup` rendering, and merge `#game-event-rail` + `#game-play-rail` into one unified `#review-side-rail` with Group Review top precedence and full League/osu!/CS2 parity.

### Task 4.1: Separate producer availability, capture enablement, and review visibility (+ mixed-sidecar order)
- [ ] **Red (`tests/player_core.rs`, `src/library/scan.rs`, `src/cloud/upload_request.rs`):** Add tests verifying:
  - `reviewEnabled` is passed explicitly rather than overloading `presentation === null` (`ui/library.js:854`, `ui/app-core.js:358`):
    - **Uninstalled producer (`presentation === null`, `reviewEnabled === true`):** renders stored `plugin_data` (card, metadata, markers, intervals, facets). Test the existing `scan.rs:869` fixture (`game_key: cs2`, uninstalled `producer_id`) *while bundled CS2 remains installed*, plus a fully unknown game.
    - **Review disabled (`reviewEnabled === false`):** hides game metadata, game markers, AND the interval-only rail (fixing `library-rails.js:24`), while preserving user bookmarks.
    - Select v1 settings/presentation by `producer_id`, keeping `game_key` for attribution.
  - Mixed standalone sidecars resolve `plugin_data` v1 identity ahead of legacy marker fallback in both Library (`src/library/scan.rs:318`) and Cloud (`src/cloud/upload_request.rs:266`).
- [ ] **Green:** Thread explicit `reviewEnabled` and `producer_id` lookup through `app-core.js`, `library.js`, `library-rails.js`, and `review-timeline.js`; fix mixed-sidecar precedence in `scan.rs` and `upload_request.rs`.

### Task 4.2: Slot 2 — Generic Metadata Panel (`PlayerCore.resolveMetadataGroups`)
- [ ] **Red (`tests/player_core.rs`, `tests/ui_contract.rs`):** Add tests verifying:
  - `PlayerCore.resolveMetadataGroups(clip, presentation, options)` translates both legacy League `player_summary` (via the single legacy host adapter: champion `portrait`, summoner spells `icon_strip` with `layout: "stack"`, KDA `stats` with secondary text, item build `icon_strip` with `layout: "row"`) AND `plugin_data` v1 `metadata_groups` (+ `partial_notice`) into one canonical group list.
  - `renderGameMetadataPanel` renders strictly generic group types (`portrait`, `icon_strip`, `stats`, `key_values`, `partial_notice`) with zero `summoner_spells` / `item_build` checks in `library-rails.js`, honors `reviewEnabled`, and stays hidden in group mode.
- [ ] **Green (`ui/player-core.js`, `ui/library-rails.js`, `ui/styles.css`, `src/game_plugins.rs`):** Implement `resolveMetadataGroups`, update `LEAGUE_PROFILE_MANIFEST_JSON` metadata panel descriptors, simplify `renderGameMetadataPanel` using generic layout classes, and keep CS2 portrait subtitle/stats rendering cleanly.

### Task 4.3: Slot 1 — Unified Right Side Rail (`#review-side-rail`)
- [ ] **Red (`tests/player_core.rs`, `tests/ui_contract.rs`, `tests/library_groups.rs`):** Add behavioral tests BEFORE changing DOM/pins verifying:
  - `PlayerCore.resolveReviewRail(clip, options)` produces one canonical rail model with `mode: "group" | "events" | "intervals" | "none"`:
    - **Group precedence & lifecycle:** open a group member, let delayed game detail arrive, then switch clips before another detail request completes — `review-player.js:734` generation guard discards stale detail, group controls retain precedence, and game metadata stays hidden. Strengthen `tests/library_groups.rs` to test summary-only marker counts affecting sort order plus actual row keyboard, drop, and context-menu handlers.
    - **Event rows (`mode: "events"`):** League local-assist actor/victim portraits, objective actor/minion fallback + rail-specific icon + allegiance tint, independent rail vs timeline filter toggles (`player-core.js:1991`), and collapse behavior; CS2 Match events with human labels, badges, target, allegiance, and manifest/generic header (no hardcoded `"Rounds"` at `library-rails.js:450-451`).
    - **Interval rows (`mode: "intervals"`):** Typed title/meta spans so osu! play rows preserve styled difficulty, mods (hiding `CL`/`NOMOD`), star rating (`ui_contract.rs:3131-3143`), cover art, pass/fail/incomplete, rank, accuracy, PP, pending seek selection hold (`osu_play_rail_click_holds_selected_play_during_seek`), and right-click export range (only for positive, closed, exportable intervals); zero-play osu! rail stays hidden; generic `plugin_data` v1 interval rows show stats and keep explicit-click HTTPS links separate.
  - DOM/CSS migration preserves unconditional rail toggle binding (`main.js:817`), seek sync, distinct event vs interval selection state machines, and explicit `[hidden] { display: none; }` CSS on `#review-side-rail` (`styles.css:4165`) so `.review-body` stays strictly single-rail.
- [ ] **Green (`ui/player-core.js`, `ui/library-rails.js`, `ui/review-player.js`, `ui/main.js`, `ui/index.html`, `ui/styles.css`):** Consolidate `#game-event-rail` and `#game-play-rail` onto `#review-side-rail` and migrate obsolete Slice 4 pins (`tests/ui_contract.rs:1829-1832`, `:2444`, `:7355-7357`, `:8260`, `:8281`).

### Task 4.4: Verify Slice 4 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 5 — Slot 6: Declarative Settings Dialog Tabs & Scoped Host Workflows

**Objective:** Drive plugin Settings dialog tabs from typed declarative descriptors backed by live status providers, scoped host-owned workflows, and `games.plugins.<id>.config`, removing hardcoded `osu_account` / `osu_plays` / `cs2_gsi` tab switches and `plugin.id === "league_of_legends" | "osu" | "cs2"` branches from `settings-game-plugins.js` while preserving 100% of osu! OAuth, CS2 GSI, and League workflows.

### Task 5.1: Declarative Settings Tab, Status Provider, & Host Workflow Schema
- [ ] **Red (`src/game_plugins/tests.rs`):** Add manifest validation tests verifying `PresentationManifest.settings_tabs` supports:
  - Controls: `toggle`, `checkbox_group` (with optional section headers), `select`, `text`, `secret` (**native credential bindings only — rejected on `config.*`**), `info_list` (static or status-provider-backed), `form_group` (atomic multi-field submit + shared busy state), `workflow_action` (named host-owned workflow ID), and `help_link` (`https://`-only external link).
  - Bindings: `review.*`, `config.*`, and allowlisted first-party native bindings (e.g., League's top-level `settings.league.record_replay` / `record_unknown` which drives the recording-gate refresh).
  - Status providers (`osu_api_status`, `cs2_gsi_status`) and declarative visibility/label predicates so CS2 buttons and status text react to live status without `if (plugin.id === "cs2")` switches.
  - Ownership enforcement: first-party/bundled plugins (`league_of_legends`, `osu`, `cs2`) may only reference their own allowlisted native bindings, status providers, and workflows; non-bundled worker manifests may only declare `config.*` (non-secret) controls and `https://` `help_link`s.
- [ ] **Green (`src/game_plugins.rs`, `plugin-seeds/cs2/clipline-plugin.json`):** Implement full `settings_tabs` schema & ownership validation and declare `settings_tabs` on League, osu!, and bundled CS2 manifests.

### Task 5.2: Declarative Settings Renderer, Host Workflow Registry, & Behavioral Parity Tests
- [ ] **Red (`tests/ui_contract.rs`):** Add behavioral DOM-stub/Boa tests FIRST (before deleting specialized forms) covering:
  - Dynamic tab bar renders tabs from `plugin.presentation.settings_tabs` and wires click listeners after render (`main.js:908`).
  - **osu! parity (`osu_account` host workflow):**
    - Atomic 3-field `save_osu_api_settings` with nested `request` (blank secret sent as `null`) awaited before `test_osu_api_connection`, with shared busy state.
    - Behavioral test for `osuStatusGeneration` late-response cancellation, foreground check, and failed-save abort (never calls test after failed save).
    - Immediate commit patches both draft and baseline so Settings never goes dirty, while preserving backend-owned fields (`client_id`, `user`, `credential_target`, `last_connected_username`).
    - Local setup guide invokes named native workflow `open_osu_api_setup_guide` (not an `https://` link; no fabricated `"Clear credentials"` button).
  - **CS2 parity (`cs2_gsi` host workflow):**
    - Live `cs2_gsi_status` provider renders `Detected CS2 folder location:` and drives dynamic button visibility/labels.
    - Two-phase `cs2_gsi_plan_install` → explicit confirmation showing `plan.cfg_path` → `cs2_gsi_install({ cfgPath: plan.cfg_path, confirmed })`, verified through actual click paths for **both** confirm and cancel (cancel still invokes `cs2_gsi_install` with `confirmed: false`).
    - Seeded `cs2_gsi_browse_folder` + cancel handling, port-conflict `cs2_gsi_rebind`, running-CS2 restart notice, `default_enabled: false`, and Supported Games enable-triggered setup prompt.
  - **League parity:** independent `match_events` / `timeline_markers` review toggles, master `Show League match details` toggle, and top-level `settings.league` (`record_replay` / `record_unknown`) checkboxes driving gate refresh.
  - **Generic `config.*` controls:** read/write `gamePluginSettings[plugin.id].config`, call `syncGamePluginSettingsDraft()` (since the dialog lives outside `#settings-page`, `settings.js:714`), and update `syncSettingsChangeIndicators()`.
- [ ] **Green (`ui/settings-game-plugins.js`, `ui/settings.js`, `ui/main.js`, `ui/index.html`, `ui/styles.css`):** Implement the declarative tab/control renderer + scoped host workflow & status-provider registry.
- [ ] **Green:** Once all behavioral parity tests pass, remove hardcoded `GAME_PLUGIN_SETTINGS_TAB_DEFINITIONS`, specialized `renderOsuAccountSettingsTab` / `renderOsuPlaysSettingsTab` / `renderCs2GsiSettingsTab` tab switches, and `if (plugin.id === "league_of_legends" | "osu" | "cs2")` renderer branches, and migrate obsolete Slice 5 pins (`tests/ui_contract.rs:2301`, `:3092`, `:8161-8206`).

### Task 5.3: Verify Slice 5 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 6 — Cross-Surface Regressions, Dead-Branch Audit, & Real WebView2 Verification

**Objective:** Verify cross-surface interactions across League, osu!, CS2, Group Review, Uninstalled/Unknown clips, and Tray Lifecycle; enforce the generic-renderer architecture boundary with an automated audit test; and run real WebView2 end-to-end acceptance before closing M3.

### Task 6.1: Cross-surface parity suite & dead-branch architecture audit
- [ ] **Red/Verify (`tests/player_core.rs`, `tests/gallery_search_core.rs`, `tests/library_groups.rs`, `tests/ui_contract.rs`):** Add cross-surface integration & architecture-audit tests covering:
  - End-to-end League clip (card, search, timeline, kill feed + local assist duel portraits, independent filters, metadata strips, top-level recording gates).
  - End-to-end osu! clip (session card, interval blocks, typed play-rail spans + cover + pending seek + range export, OAuth save-before-test + generation guard).
  - End-to-end CS2 clip (manifest + stored `map:`/`team:` facets, bounded card ticks, `round_start` flag + `14` sublabel, portrait/stats metadata, Setup workflow + enable prompt).
  - End-to-end Group Review + Uninstalled producer (while bundled CS2 is installed) + Unknown game + mixed legacy/v1 sidecar + immediate post-export search/ticks/open-clip.
  - **Dead-branch architecture guard (`tests/ui_contract.rs`):** asserts generic UI renderers (`gallery-search-core.js`, `library-gallery.js`, `library-cards.js`, `review-timeline.js`, `library-rails.js`, `settings-game-plugins.js`) contain zero hardcoded `plugin.id === "league_of_legends"`, `plugin.id === "osu"`, `plugin.id === "cs2"`, `LOL_TYPE`, `MARKER_TICK_VARS`, `MARKER_IMAGES`, `MARKER_ICONS`, hardcoded `"Rounds"`, or `summoner_spells` / `item_build` rendering branches — verifying legacy sidecar translation is isolated to the single explicit legacy host adapter in `player-core.js` (and CS2's `Round <N>` sublabel helper is explicitly allowlisted until a future `plugin_data` schema minor bump).

### Task 6.2: Final M3 verification, live WebView2 + Tray Lifecycle checklist, & handoff
- [ ] Run `$env:CI = "1"; cargo test --workspace` (100% green).
- [ ] Run fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings` (zero warnings).
- [ ] Verify real desktop WebView2 acceptance (launching via Paseo terminal):
  - Cold tray start -> restore window -> verify League, osu!, CS2 (including mock Mirage clip), Group Review, and Settings tabs.
  - Destroy WebView2 to tray during an active recording/plugin session -> restore -> verify live status replay (`main.js:1296`, `webview.rs:196`).
  - End recording session while hidden in tray -> restore -> verify finalized clip + `plugin_summary` ticks & facets appear cleanly.
  - Offline interval-only clip review/search + immediate marker-inclusive trim export -> verify ticks, search facets, and Open clip work before rescan.
- [ ] Update `handoff.md` with M3 completion summary and open/merge final M3 PR into `develop`.
