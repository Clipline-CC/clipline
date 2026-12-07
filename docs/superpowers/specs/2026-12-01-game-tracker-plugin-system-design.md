# Game Tracker Plugin System Design

**Date:** 2026-12-01  
**Status:** Approved (v3)  
**Supersedes:** The "no community-installable integrations" boundary in `2026-06-29-first-party-supported-games-design.md` (while preserving its host-owned capture/I/O boundary, anti-cheat discipline, and first-party League/osu! stability).

## Goal

Enable game communities to build, test, and maintain rich game trackers for Clipline — with custom right-side rails, bottom metadata panels, timeline markers and intervals, gallery card formatting, search facets, and settings — **without forking Clipline, writing Rust, or waiting on core app PRs**.

At the same time:

- Protect Clipline's ~10.76 MB regular installer footprint (`10,759,237` bytes as of Nightly 1.0.15), low idle/active RAM profile, and capture stability.
- Keep League of Legends and osu! on their hardened native Rust backends with zero regressions and 100% compatibility with existing clips on disk.
- Prove the high-risk pieces early (**sidecar safety + isolated worker + CS2 end-to-end pilot + Windows measurements**) before refactoring all six UI surfaces or building community distribution.

### Core Principle

> **Community code derives structured data; Clipline owns all I/O and renders all UI.**

A v1 community plugin contains:
1. A manifest (`clipline-plugin.json`) declaring game detection, connector requirements, settings schema, facets, and declarative UI bindings.
2. Static raster assets (PNG/WebP icons).
3. One pre-bundled, pure, synchronous ES2020 module (`transform.js`) that maps host-delivered telemetry into Clipline markers, intervals, metadata, facets, and card summaries.

A plugin **never** receives raw network sockets, arbitrary filesystem access, OS credentials, arbitrary process command lines, or executable code in the main WebView2.

---

## Context and Motivation

Clipline's June 2026 spec (`2026-06-29-first-party-supported-games-design.md`) removed an earlier data-only zip package system because profiles could only name capabilities compiled into Rust (`league_live_client`), giving communities no real independence.

Since then, League of Legends, osu!, and CS2 GSI exploration established two boundaries:

1. **Data-only event mapping cannot express real game trackers.** CS2 Game State Integration (GSI) sends out-of-order phase flags and silently switches `player` data to a spectated teammate when the local player dies; League requires clock anchoring and disguise-safe attribution; osu! correlates window titles and paginated API scores onto recording windows. Expressing stateful diffing requires real code.
2. **Host-owned I/O and UI eliminate the highest-risk failure modes.** In `osu_enrichment.rs` and `osu_api.rs`, the hardest safety code is atomic file replacement, reparse-point checks, quarantine, retry backoff, single-flight leases, `gc::lock_clip_mutations` lock ordering, and Credential Manager transactions. In `league_gate.rs` (~245 lines of state machine plus tests), gate verdicts must stay tightly coupled to detection generations and manual-recording bypass. Communities should write game-specific derivation logic, never host I/O or privileged UI code.

---

## Constraints

- **Enforceable anti-cheat boundary:** Community plugins have no DLL injection, no game memory reads, no process hooks, no raw `process_command_line` access (Riot command lines contain `--remoting-auth-token`), and no raw lockfile/filesystem reads. Only explicitly reviewed, official or benign game telemetry protocols are exposed via host connectors.
- **No third-party JS in the main WebView2:** `apps/clipline-app/tauri.conf.json` sets `"withGlobalTauri": true`. Shadow DOM isolates CSS only; any script in the main origin can call arbitrary Tauri commands (`delete_clip`, `save_settings`, credential writes, Cloud uploads).
- **Bounded capture impact:** Plugin execution runs out-of-process with bounded ingress queues, below-normal CPU priority, CPU rate caps, and a watchdog. A crashed, OOMing, or spinning worker must never interrupt capture, encoding, or full-session recording (verified by measured frame-drop and latency budgets on Windows).
- **Tray WebView2 destruction:** Minimizing to tray destroys the WebView2 window (`apps/clipline-app/src/app/window.rs:82-98`). All live plugin state lives in Rust/worker memory, and `frontend_ready` (`apps/clipline-app/src/app/webview.rs:172`) must replay a revisioned plugin status snapshot.
- **Zero user runtime dependencies & measured installer budget:** Gamers must not install Node.js or Python, and Clipline must not bundle a ~60–100 MB Node/Bun runtime. Any runtime added to the installer (`clipline-plugin-host.exe`) must pass explicit compressed-size, RAM, and startup gates in M2.
- **Clips outlive plugins:** Saved clips must remain reviewable, trimmable, and searchable offline and after a plugin is disabled or uninstalled.
- **Platform & license discipline:** Neutral wire formats, JSON-patch logic, checked audio-field extraction, trim-rebasing, clock projection, and the Boa worker step engine/protocol live in neutral crates (`clipline-events`, `clipline-plugin-protocol`, and `clipline-plugin-runtime`) so they run on both Ubuntu and Windows CI. Windows-only process isolation, Job Objects, file replacement, recorder/compilation integration, and WebView2 tests live in Windows-gated crates/modules, with `unsafe` confined to `windows/` modules. First-party code stays `MIT OR Apache-2.0`; no GPL dependencies.

---

## Alternatives Considered

1. **Paseo-style trusted Node/TS subprocess + main-webview JS:** Rejected. Bundling Node/Bun adds ~60–100 MB to a 10.76 MB installer, unsandboxed subprocesses violate Clipline's anti-cheat boundary, and main-webview JS exposes `__TAURI__`.
2. **In-process QuickJS (`rquickjs`) with async host APIs:** Rejected. An in-process C engine crash or OOM takes down an active recording, `rquickjs`'s heap limit is ineffective with custom allocators, upstream warns against untrusted bytecode, and bridging async promises/cancellation across Rust and JS adds unnecessary complexity.
3. **Pure declarative JSON event-mapping DSL:** Rejected for telemetry derivation (kept for UI). Stateful diffing for GSI/telemetry quickly degrades JSON rules into an awkward, hard-to-debug mini-language.
4. **WebAssembly (Wasmtime / Component Model):** Deferred. Stronger in-process sandboxing, but higher authoring friction for game communities than pre-bundled JS/TS. The stdio JSONL worker boundary keeps WASM pluggable later if ever warranted.
5. **Rewriting League of Legends and osu! in JS:** Rejected. Both have hardened native Rust adapters handling undocumented Riot quirks and complex osu! recovery/batching; rewriting them in JS creates high regression risk for zero user benefit.

---

## Architecture Overview

```text
┌───────────────────────────────────────────────────────────────────────────┐
│ Clipline Core (Rust, clipline-app.exe)                                    │
│                                                                           │
│  Detection & Mode Policy ──► Capture / Encoder / MP4 (isolated hot path)  │
│  Native First-Party Adapters: League (Live Client + LCU), osu! (API/title)│
│  Public Host Connector (M2): CS2 GSI loopback HTTP push + typed cfg writer│
│  Lossless Sidecar JSON Patcher + Neutral Trim/Rebase (clipline-events)    │
│  Revisioned Plugin Snapshot (survives tray WebView2 destroy/recreate)     │
└────────────────┬─────────────────────────────────────────┬────────────────┘
                 │ stdin/stdout bounded JSONL              │ Tauri IPC
                 │ (Job Object + CPU cap + watchdog)       │ (+ M4 image proto)
                 ▼                                         ▼
┌──────────────────────────────────────┐   ┌────────────────────────────────┐
│ clipline-plugin-host.exe (externalBin│   │ WebView2 UI (host-owned only)  │
│  • boa_engine (rejecting loader)     │   │  • Declarative host slots:     │
│  • Pure sync step(state, input)      │   │    Rail, Metadata, Timeline,   │
│  • Below-normal priority + CPU cap   │   │    Cards, Search, Settings     │
│  • Kill/respawn + circuit breaker    │   │  • Zero third-party JS/CSS     │
└──────────────────────────────────────┘   └────────────────────────────────┘
```

---

## Detailed Design

### 1. Sidecar Compatibility & Storage Contract (M1)

#### Compatibility Rules (Explicit by Write Kind)
Every write path touching `.markers.json` or `clipline-session.json` falls into one of three categories with strict rules:

1. **Strict writer rule (protects builds already in the wild):**
   - `GameId` and `EventKind` (`crates/clipline-events/src/schema.rs`) remain **closed and `Copy`**. We do **not** add `Unknown(String)` variants (which would break `Copy` across ~417 references in 76 files, break `plugin_id_for_game_id -> &'static str`, get dropped by `filter_review_markers`, and still fail parsing on already-shipped Clipline builds).
   - **Plugins write ONLY to `plugin_data`, never to legacy `markers[]` or `plays[]`.**
   - Legacy League and osu! adapters continue writing their existing shapes (`markers[]`, `player_summary`, `plays[]`, `ClipGame.queue`) with zero on-disk migration.

2. **Lenient `plugin_data` reading on every reader + lossless in-place JSON patching:**
   - **Universal reader tolerance:** Every sidecar reader (`read_markers_raw`, `read_markers_checked`, `library/scan.rs`, `audio_selection.rs`, `export_trim.rs`, `compilation.rs`) holds `"plugin_data"` as raw `serde_json::Value` and dispatches on `schema_version` only when interpreting it. An unsupported `schema_version` or malformed `"plugin_data"` is **never** a whole-sidecar parse failure: it is treated as absent for display, **preserved in place** on in-place edits, and **dropped** on derivative trims.
   - **M1 stays opaque on `plugin_data`:** M1 ships lossless preservation and opaque handling in Stable without freezing the v1 typed schema early; the typed `plugin_data` v1 parser, writer, and trim-rebasing ship together in M2 alongside CS2 (the first real writer), so any v1 schema adjustments found during CS2 dogfooding happen before Stable commits to v1.
   - **In-place edits preserve unknown JSON values:** Affected writers (`set_clip_audio_selection_file`, `write_plays_sidecar_unlocked`, `write_session_game_meta`) use a neutral JSON-patch helper in `clipline-events` that parses the existing sidecar as `serde_json::Map<String, serde_json::Value>`, validates only the fields owned by that operation via a narrow typed view, patches only those owned keys, and writes atomically — preserving all other top-level and nested JSON values (including future `bookmarks[].label`, opaque `plugin_data`, and future session fields). Guarantee is **preservation of JSON values** (not byte-for-byte formatting).
   - **Reader-version floor:** Ship M1 in a Stable release before M2 emits `plugin_data`. Accepted downgrade limitation: if a build predating M1 rewrites `.markers.json`, it will drop `plugin_data` (while still parsing the rest of the sidecar because legacy `markers[]` never contains unknown enum variants).

3. **Compilation mute-safety & `ClipGame.queue` tolerance (release-blocking bugs fixed in M1):**
   - **Compilation (`library/compilation.rs:223`):** Currently reads sidecars through `read_markers_raw`, which converts any parse error into `None` and falls back to default audio selection — meaning an unreadable future plugin section would **silently unmute a clip with `selected_audio_track_ids: []`**. Fix:
     - Provide a neutral checked audio-metadata extraction helper in `clipline-events` that distinguishes *file absent* (`Ok(None)`) from *unreadable/corrupt* (`Err(...)`), and parses `audio_tracks` + `selected_audio_track_ids` independently of `plugin_data`.
     - Wire `library/compilation.rs` to use this checked helper: an unsupported future `plugin_data.schema_version` keeps audio selection intact, while corrupt/unreadable sidecar JSON **fails the compilation explicitly** rather than silently unmuting tracks.
     - Release-blocking test fixtures: future `plugin_data.schema_version = 99` + `selected_audio_track_ids: []` across scan, audio selection, trim export, and compilation.
   - **`ClipGame.queue` tolerance (`library/types.rs`, `library/scan.rs:113`):** Currently an unknown `LeagueQueueCategory` fails the entire `clipline-session.json` parse, silently losing the session's game `id`, `name`, and library icon. Fix: deserialize `queue` leniently so an unknown queue value degrades `queue` to `None` while preserving `id`, `name`, and any extra fields.

4. **Derivative writes have explicit projection rules (separate "preserve" from "derive"):**
   - **Trim (`library/export_trim.rs`, core crop logic moved to neutral `clipline-events`):**
     - Uses actual keyframe-aligned `[aligned_start_s, aligned_end_s)`.
     - **Unknown or malformed `plugin_data` (and all opaque `plugin_data` in M1):** **dropped** in the trimmed derivative (never copy un-rebased time-bearing data into a trimmed clip).
     - **`include_markers: false`:** omits `plugin_data` completely (along with legacy `markers`, `plays`, `player_summary`, `bookmarks`) while retaining `audio_tracks` and `selected_audio_track_ids`.
     - **`include_markers: true` (supported `plugin_data.schema_version == 1`, shipped in M2):**
       - `game_key` and `game_name` (plus `producer_id` and `producer_version`) are carried forward so trimmed standalone clips retain game attribution.
       - `markers`: half-open `[start_s, end_s)` rebased to `t_s - start_s`; `kinds` trimmed to referenced kinds (or preserved).
       - `intervals`: closed `[t_start_s, t_end_s]` kept iff `t_end_s > start_s && t_start_s < end_s`, clamped to `[0.0, end_s - start_s]`. Open-ended intervals (`t_end_s: None`) in a saved sidecar mean **"unknown duration / point-anchored"** and are kept iff `t_start_s >= start_s && t_start_s < end_s`, rebased to `t_start_s - start_s` (matching existing `crop_play`).
       - `facets`: carried forward (clip-relevant game context such as map/mode).
       - `card` and `metadata_groups`: **omitted on trimmed subclips** by default so a 10-second highlight is not labeled with whole-match stats (unless a field is explicitly marked `scope: "clip"` in v1).
       - Note: trims of a clip with a pending enrichment job are not enriched (matching existing osu! behavior).
     - Update `has_marker_sidecar_content` to return `true` when `plugin_data.is_some()`.
   - **Compilation (`library/compilation.rs:85-94`):** Keeps its existing empty-timeline behavior (`game: None`, empty `ClipMarkers`) in M1. Multi-clip merged timelines are explicitly out of scope for this spec.

#### Self-Contained `plugin_data` v1 Schema (One Producer per Clip, Frozen & Written in M2)
Stored as an optional `"plugin_data"` object inside `.markers.json` (no extra per-plugin sidecar files, preserving `clipline-storage`'s fixed sidecar suffix array for rename, delete, and GC). No opaque `ext` field is included because plugin code never executes at review time.

- `schema_version: 1`
- `game_key: String` and `game_name: String` — host-resolved game identity persisted directly in `plugin_data` (and carried through marker-inclusive trims) so a standalone clip moved away from `clipline-session.json` still resolves its game in both Library (`library/scan.rs`) and Cloud (`cloud/upload_request.rs`), even if it is interval-only and the plugin is uninstalled.
- `producer_id: String` — single designated producer per clip.
- `producer_version: String`
- `partial: bool` — `true` if records were trimmed by sidecar budget, save-flush deadline, or worker circuit breaker.
- `kinds: BTreeMap<String, MarkerKindDef>` — declared **once** per sidecar (`category`, `label`, `glyph`, optional `icon_ref`) so individual markers stay compact and self-contained.
- `markers: Vec<PluginMarker>` — `id: String`, `t_s: f64`, `kind: String` (key in `kinds`), optional `label_override`, `actor`, `target`, `allegiance` (`friendly | enemy | neutral`), `badges`, `importance: u8`, `involves_local_player: bool`.
- `intervals: Vec<PluginInterval>` — `id: String`, `t_start_s: f64`, `t_end_s: Option<f64>`, `title`, `subtitle`, optional `image_ref`, `badges`, `stats`, optional `url`, `estimated: bool`, `exportable: bool`.
- `metadata_groups: Vec<MetadataGroup>` — host-typed portrait, icon strip, stat, and key/value groups.
- `card: Option<CardSummary>` — precomputed `title`, `subtitle`, optional `icon_ref`, up to 2 `stats`, and `search_text`.
- `facets: Vec<StoredFacet>` — `{ key, label, value, value_label }` stored directly in the sidecar so gallery search and chips continue working offline and after plugin uninstall.

**Uninstall, local-asset boundary & render-time safety:**
- When a plugin is disabled or removed, `plugin_data` still renders full labels, glyphs, category colors, interval titles/stats, card text, facet chips, and game attribution (`game_key`/`game_name`); missing `asset:` icons degrade cleanly to category glyph / text fallback.
- **Host-enforced local `asset:` boundary:** Local `asset:<id>` references **never** perform raw filesystem path lookups at render time. When a plugin is loaded (bundled or Developer Mode folder), the host scans only the plugin's `assets/` root (rejecting `..`, absolute paths, and Windows symlinks/reparse points), validates raster magic bytes (PNG/WebP), byte caps, and header-sniffed dimensions, and registers each file in an explicit per-producer allowlist map `(producer_id, asset_id) -> validated asset`. At render time, a sidecar `asset:<id>` resolves strictly through that registered map for the clip's `producer_id`; unknown IDs, uninstalled producers, or out-of-root paths fall back to the category glyph.
- **Sidecar URLs are untrusted:** `.markers.json` files are user-writable and shareable. At render time, Clipline validates every `url` (must be `https://`, opened only on explicit user click) and every remote `image_ref` (must be `https://` and match an installed producer's allowlisted image origins or an already-cached local asset — otherwise ignored with fallback).
- **Gallery payload bounds:** `list_clips` does not need to ship every full marker/interval payload for hundreds of gallery cards; send summary fields (`card`, `facets`, `duration_s`, and compact tick offsets/categories) to the gallery and load full `plugin_data` when opening a clip for review.
- **Game attribution fallback:** Both `library/scan.rs` (`game_from_markers`) and `cloud/upload_request.rs` prefer `clipline-session.json` when present, and fall back to `plugin_data.game_key` + `plugin_data.game_name` (then legacy `GameId` markers) for standalone or interval-only clips.

---

### 2. Live Telemetry Time Model, Recording Ownership & Resource Budgets

Live telemetry never has a single clip-relative offset because two overlapping replay saves project the same recording event to different positions in each saved clip.

1. **Recording-timeline projection, save cutoffs & ongoing intervals:**
   - Every accepted live connector observation is stamped by the Rust host with a monotonic sequence number (`obs_seq`) and recording-timeline offset (`obs_recording_s`, anchored to `RelativeClock` / `recording_t0`).
   - Live worker outputs emit recording-timeline positions (`t_recording_s`, defaulting to `obs_recording_s` or host-validated source-clock offset within a bounded window).
   - All live markers and intervals flow through `MarkerLog` (extended for `plugin_data`). During replay-buffer recording, closed entries older than `retained_from_s` are pruned, while **ongoing open intervals (`t_end_s: None` in live state) are retained across buffer pruning** as long as they remain open.
   - **Save cutoff off the capture loop:** When a replay or full-session save captures `[start_s, end_s)`, the recorder captures `cutoff_seq` (the highest accepted `obs_seq` with `obs_recording_s < end_s`) and finalizes the marker sidecar **off the capture loop**. Sidecar finalization waits up to a bounded flush deadline (e.g. 250 ms) for the worker to complete steps through `cutoff_seq`; if the deadline expires (or the worker failed/tripped its breaker), Clipline writes the sidecar immediately with `plugin_data.partial = true`.
   - **Projecting ongoing intervals & multi-match replays:** When projecting `[start_s, end_s)` into a saved clip while a live interval is still ongoing (`t_start_s < end_s` and live `t_end_s == None`), the saved copy clamps the interval to `[max(t_start_s, start_s) - start_s, end_s - start_s]` with `estimated: true` — while leaving the live interval open in `MarkerLog` for future saves. (Thus in saved sidecars, `t_end_s: None` unambiguously means "unknown duration / point-anchored".) If a replay spans a match boundary, the saved clip receives the `card`, `metadata_groups`, and `facets` snapshot of the **match active at clip end (`end_s`)**.
2. **Emission & update semantics:**
   - **Markers:** Upserted by stable `id` within the active match/session (or appended if `id` is new).
   - **Intervals:** Upserted by stable `id`. Opening a live interval emits `{ id, t_start_s, t_end_s: None, ... }`; closing it emits the same `id` with `t_end_s: Some(...)`. Any interval still open when a match/session ends is closed by the host at the match/session end timestamp (with `estimated: true` if unclosed by the plugin).
   - **Match boundaries:** Ordered list of operations per step (supporting `[EndMatch, StartMatch]` before new events in a single batch, matching League's existing continuity behavior in `markers.rs:362`). Each `StartMatch` opens a new match snapshot record in `MarkerLog` so clips from a multi-match session resolve the snapshot active at their `end_s`.
   - **Missing vs. empty fields:** Omitting `card` / `metadata_groups` / `facets` leaves the current snapshot unchanged; explicit `null` / `[]` clears it.
3. **Recorder backpressure & overflow recovery:**
   - The recorder loop (`apps/clipline-app/src/service.rs:556`) must **not** drain an unbounded telemetry channel to empty. Use a bounded ingress queue (e.g. 64 items) and process at most a small fixed budget per capture-loop tick (e.g. 8 messages).
   - If the host must drop incoming telemetry frames due to overload, it does **not** drop silently (which would corrupt edge-triggered diffing). Instead, it sets a `telemetry_dropped` flag delivered on the next `step()` so the plugin resets its diff baseline on the next full snapshot.
4. **8 MiB sidecar budget (`apps/clipline-app/src/util.rs:14`):**
   - Core data (`audio_tracks`, `selected_audio_track_ids`, `bookmarks`, legacy fields) is always reserved first.
   - `plugin_data` is capped strictly below the remaining budget (e.g. **2 MiB max serialized**, plus hard count caps: e.g. 2,000 markers, 500 intervals, 100 kinds, 32 facets).
   - When the cap is reached, the host drops lowest-importance non-local markers first, sets `plugin_data.partial = true`, and surfaces a non-blocking "partial tracking" indicator — **never** failing to write bookmarks or audio metadata.

---

### 3. Detection, Identity, Mode Policy & CS2 Connector (M2)

#### Plugin ID Grammar & Registry
- Plugin IDs use canonical lowercase slugs matching **`[a-z0-9][a-z0-9_]{0,63}`** (no `-`, `.`, `/`, or `\`), matching `validate_game_profile_id` (`game_plugins.rs:482-491`), `normalize_game_plugin_id` (`settings/games.rs:319-327`), and icon-cache filenames (`game_plugins.rs:350`), and disjoint from the `custom-` and `steam-` namespaces by construction. Built-in IDs (`league_of_legends`, `osu`, `cs2`, `valorant`) are reserved.
- Replace the static `OnceLock` catalog (`game_plugins.rs:385`) with an immutable-snapshot registry (`Arc<RwLock<GameRegistry>>`) so dynamic reload in M4 does not require restarting Clipline.
- Persist a session's `game_key` + `display_name` separately from `producer_id` (and mirror `game_key` + `game_name` into `plugin_data`). Preserve existing detection precedence (built-ins, custom rules, disabled rules, Steam launch prompts). **v1 enforces one active tracker per executable** (duplicate executable match is rejected at load time, except for an explicit Developer Mode local override in M4; multi-tracker user selection is deferred).

#### Mode Policy (League vs. CS2)
- **League of Legends** stays on its native pre-recording mode classifier bound to `(process_id, hwnd, detection_generation, deadline)` — preserving the all-categories-enabled fast path, current-settings evaluation, manual-session bypass, and `Unknown` fallback on timeout.
- **osu!** title history (`runtime_types.rs:118`) is bound to the game process instance (`process_id` + process creation time) so carry-forward never selects a previous launch's last song.
- **CS2 v1 is replays-only and ungated.** Unlike League (where `League of Legends.exe` opens only in-match and LCU answers immediately), `cs2.exe` sits in main menus until a map loads, so a detection-time mode gate would always time out to `Unknown`. A per-match / match-armed recording gate for CS2 full-session recording is deferred to a later spec once CS2 replay tracking is proven.

#### Host-Owned CS2 GSI Connector (Only Public Connector in M2)
To keep M2 focused and avoid shipping unused abstractions, **M2 ships only the CS2 GSI connector** (`loopback_http_push` + typed CS2 config installer). Generic HTTPS effects, OAuth/secrets, `window_title_stream`, and `loopback_http_poll` are deferred to M5.

1. **Typed CS2 config writer (no free-form manifest templates):**
   - Free-form manifest templates targeting the game directory would let a malicious plugin write `autoexec.cfg`.
   - Instead, Clipline provides a **typed host-owned CS2 GSI config installer** that generates the entire Valve KeyValues `.cfg` file itself from fixed safe fields (URI, Clipline auth token, timeouts, requested GSI data sections).
   - Fixed filename: `gamestate_integration_clipline.cfg` inside the verified Steam CS2 `game/csgo/cfg/` directory (discovered via Steam library folders, with user-browse fallback for alternate installs).
   - Safety: requires explicit user confirmation before writing; checks every path segment against symlinks/reparse points; writes via sibling temp + atomic replace; detects manual edits/drift; records a content hash so uninstall/cleanup removes the file **only** if unchanged and Clipline-owned.
   - If CS2 is already running when the config is installed, Clipline informs the user that CS2 reads GSI configs on launch and must be restarted once.
2. **Stable persisted loopback listener:**
   - Persists an allocated local port and generated random bearer token in Clipline's local config (CS2 reads the `.cfg` only at launch, so the port must remain stable across launches).
   - Binds `127.0.0.1:<port>` **before** publishing/writing the `.cfg`. If the persisted port is occupied by another app on startup, Clipline surfaces a clear non-blocking diagnostic and offers one-click rebind + cfg update.
   - **HTTP hardening:**
     - Accepts only `POST` to the registered path with a loopback `Host` header (`127.0.0.1:<port>` or `localhost:<port>`).
     - **Rejects any request carrying an `Origin` header** (blocks browser-based CSRF).
     - Validates the `auth.token` field in the JSON body (explicitly documented as CSRF/config-binding defense — not OS process-identity proof, since the `.cfg` is local-user readable).
     - Enforces request body size limit (e.g. 256 KiB) and rate cap; **immediately ACKs HTTP 200** without blocking on the worker so CS2 never stalls or backs off.
     - **Strips the `auth` object completely** before forwarding the payload to the worker, diagnostic logs, or developer fixture captures.
     - Associates accepted payloads with the current active CS2 detection generation (ignoring stale/menu traffic cleanly).

---

### 4. Isolated Worker (`clipline-plugin-host.exe`) Sandbox & Wire Protocol (M2)

#### Lifecycle & Process Model
- One `clipline-plugin-host.exe` child process per active plugin session (spawned when a plugin-backed game session activates; terminated cleanly on session end, plugin disable/reload, app shutdown, and before updater installation).
- Shipped via Tauri `externalBin` in both the regular NSIS installer and the standalone installer.
- **Honest code-signing note:** Clipline releases currently use detached minisign updater signatures only (no Authenticode signing yet). Both installers must diagnose a Windows-blocked `clipline-plugin-host.exe` launch (e.g. SmartScreen / App Control) cleanly in Settings without degrading capture, mirroring the FFmpeg blocked-runtime handling.

#### JS Engine & Purity Enforcement
- **Engine:** `boa_engine` inside `clipline-plugin-host.exe` (pure Rust; note that `boa_engine` is currently a dev-dependency only in `apps/clipline-app/Cargo.toml:83`, so M2 must measure its real installer size and CPU/RAM cost — with `rquickjs` inside the same worker boundary as fallback if Boa fails the M2 budgets).
- **Critical Boa 0.21.1 hardening:**
  - Install a **rejecting `ModuleLoader`** (Boa's default `Context::default()` attempts `SimpleModuleLoader::new(".")` which reads files from disk).
  - Load only the single host-supplied `transform.js` bundle string via stdin handshake (the worker never reads plugin files from disk itself).
  - Disable/stub `Date.now` and `Math.random` (the host passes deterministic `obs_recording_s` / `now_ms` in input) and reject leftover microtask/promise jobs after `step()` returns.
  - Redirect `console.log`/`warn`/`error` to bounded diagnostic messages (never raw stdout).
  - Enforce that plugin state lives solely in the returned `state` JSON value: verify determinism in the fixture runner (`clipline-plugin-test`) by randomly respawning the worker mid-replay and asserting identical outputs.

#### Windows Sandbox, CPU Protection & Fail-Closed Behavior
- **Fail-closed startup order:**
  1. Host spawns `clipline-plugin-host.exe` with `CREATE_NO_WINDOW` and an **explicit inherited-handle list** (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`) restricted strictly to stdin/stdout/stderr pipes.
  2. Host attaches the child to a **Windows Job Object** (parent retains the last job handle; handle nested-job behavior on Windows 10/11 and elevated Clipline explicitly) **before** sending the `"init"` / `"go"` message that loads any JS.
  3. If Job Object creation or assignment fails, **fail closed**: terminate the child, mark plugin tracking unavailable for this session with a diagnostic notice, and keep recording running normally.
- **Job Object & OS controls (M2):**
  - Hard process/job memory cap (initial target: 64 MB, calibrated during M2 measurements).
  - `ActiveProcessLimit = 1` (prevents spawning child processes).
  - `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (guaranteed cleanup on parent exit/crash).
  - `JOB_OBJECT_UILIMIT_*` (blocks clipboard, desktop, global atoms, display/window manipulation).
  - **CPU protection:** `BELOW_NORMAL_PRIORITY_CLASS` + `JobObjectCpuRateControlInformation` hard CPU cap expressed as a **fraction of one logical core** (e.g. 25% of one core, computed from the host's logical core count at spawn as `clamp(round(2500 / logical_cores), 1, 2500)` in Windows' 1/100th-percent units — since Windows applies the rate across all cores combined; calibrate alongside the save-flush deadline during M2) so a spinning or respawning single-threaded plugin cannot starve D3D11 capture or encoding.
  - *(Deferred to M5 / public registry)*: Full **AppContainer** isolation (which blocks network/filesystem at the OS token level and requires explicit read/execute ACLs on the per-user install directory). Low-integrity tokens are intentionally *not* claimed to block network or reads.

#### Wire Protocol, Watchdog & Recovery
- **Framing:** Newline-delimited UTF-8 JSON on stdout; stderr drained continuously on a separate reader task into a bounded ring buffer (e.g. 16 KiB). Both sides enforce a **maximum frame byte cap (e.g. 512 KiB) *before* buffering to `\n`** so an adversarial or buggy worker cannot OOM the parent.
- **Messages:**
  - Version handshake: `hello` / `hello_ack` (`protocol_version`, `plugin_id`, `session_generation`).
  - Step request: `{ req_id, session_generation, state, event, settings }`.
  - Step reply: `{ req_id, session_generation, state, markers?, intervals?, metadata_groups?, card?, facets?, match_boundaries?, status? }`.
  - Host commits `state` and outputs atomically **only** after full schema + size validation of a matching `(req_id, session_generation)` reply; late replies from prior generations are discarded.
- **Watchdog & crash-loop breaker (starts at spawn):**
  - **Initialization deadline:** Starts at process spawn and covers spawn, Job Object attach, `hello`/`hello_ack` handshake, bundle transfer, and top-level JS module evaluation (e.g. 200 ms process CPU time / 1,500 ms wall ceiling). Initialization timeouts or crashes kill the child and count toward the circuit breaker so a plugin that stalls during top-level evaluation can never linger alive.
  - **Per-step deadline:** Budgets each `step()` by **process CPU time** (queried from the child/job handle, e.g. 50 ms CPU time per step) plus a generous wall-clock safety ceiling (e.g. 1,000 ms covering pipe write + eval + serialize + read) so heavy game load doesn't trigger false timeouts.
  - On timeout, blocked stdin write, truncated frame, OOM, or crash: kill and respawn the worker, **skip the poison event** (feeding `telemetry_dropped` on the next step), and trip a **circuit breaker** (e.g. 3 failures in 60 s across init or step disables the plugin for the rest of the session with a visible Settings notice and `partial: true` on saved clips).

#### M2 Quantitative Release Gates (Measured on Windows Before Starting M3+)
Before expanding to M3–M5, measure the CS2 pilot against the Nightly 1.0.15 baseline (`10,759,237` B regular installer) and confirm:
- Compressed regular installer growth ≤ 2.5 MB (or evaluate `rquickjs` / binary-size tuning if exceeded).
- Cold workspace build time delta is acceptable for CI.
- Worker idle RAM ≤ 15 MB, peak RAM under sustained CS2 GSI ≤ 40 MB.
- Step p99 latency ≤ 15 ms under active game load.
- **Zero** additional capture/encode frame drops during a 60 fps CS2 recording session — including under an active **spinning-plugin** stress test verifying the per-core Job Object CPU cap and circuit breaker.
- Full tray WebView2 destroy/recreate cycle preserves active CS2 session state and replays cleanly on restore.

---

### 5. Declarative Host UI Contracts & Tray Lifecycle (M3)

Once M2 proves the worker and CS2 end-to-end, M3 generalizes all six host-rendered UI surfaces and migrates League of Legends and osu! UI onto them (keeping their native Rust backends intact):

| Slot | Host Contract | Hardcoded Paths Removed |
|---|---|---|
| **1. Right Side Rail** | Unified host rail supporting **event rows** (time, icon, actor/target portraits, verb, allegiance tint, badges) and **interval rows** (thumbnail, title, subtitle, badges, stats, click-to-seek, right-click export range). **Group review retains top precedence** (group playback, drag/keyboard reorder, context actions stay core-owned; game rail yields to group mode). | Separate `#game-event-rail` / `#game-play-rail` branches in `library-rails.js`. |
| **2. Bottom Metadata Panel** | Host-rendered `portrait`, `icon_strip`, `stat`, and `key_value` groups. | `summoner_spells` / `item_build` checks in `library-rails.js`. |
| **3. Timeline Overlays** | Point markers (independent rail vs. timeline filter groups preserved; bookmarks remain visible when game review is disabled; point seek lead-in preserved) and interval blocks (`[t_start_s, t_end_s]`, active highlight, estimated label). | Hardcoded `MARKER_TICK_VARS` (`library-cards.js`) and `MARKER_ICONS` (`review-timeline.js`). |
| **4. Gallery Cards** | Renders precomputed `card` + `facets` directly from clip summaries (zero plugin execution on scroll). | League/osu! branches in `player-core.js` and `library-cards.js`. |
| **5. Gallery Search Facets** | Dynamically populates `GallerySearchCore.FILTERS` from manifests and stored clip facets (preserving `lol type:` / `loltype:` aliases; deterministic prefix collision handling). | Hardcoded `LOL_TYPE` (`gallery-search-core.js`) and `library-gallery.js:387`. |
| **6. Settings Dialog Tabs** | Declarative form controls (`toggle`, `checkbox_group`, `text`, `secret`, `select`, `info_list`, `action_button`, `help_link`) backed in M3 by **native Rust action handlers** so osu! preserves save-before-test, blank-secret retention, backend-owned field preservation (`runtime_types.rs:162`), and stale-response cancellation (`osuStatusGeneration`). Keep the specialized osu! Account form until the declarative replacement passes every existing workflow test. | Hardcoded `osu_account`, `osu_plays`, and `if (plugin.id === "league_of_legends")` in `settings-game-plugins.js`. |

- **Settings persistence:** Plugin-owned non-secret settings live under `games.plugins.<id>.config` and are preserved across whole-object `save_settings` round trips.
- **Tray restore contract:** Maintain a monotonically revisioned Rust plugin/session status snapshot. On `frontend_ready`, the UI subscribes to plugin-status events before reading the snapshot, discards any event older than the snapshot revision, and explicitly clears stale UI when the snapshot is empty.
- **Image references:** M3 introduces an abstract `image_ref` type (`asset:` / `https:`) resolved by the existing URL/data-URL path so M4 can swap in the local image proxy cleanly without touching UI contracts.

---

### 6. Developer Mode & Host Image Proxy (M4)

1. **Developer Mode (local plugin folder):**
   - Opt-in toggle in Settings → Games for named pilot authors.
   - Loads manifest + `transform.js` + validated `assets/` (registered into the host's per-producer asset allowlist, rejecting traversal and Windows reparse points) from a local folder; provides **Reload**, bounded worker logs, and a permanent **"Unreviewed local plugin"** badge.
   - **Live telemetry override for CS2 pilot authors:** Because bundled CS2 owns `cs2.exe` and CS2 GSI is the sole public connector in M4, Developer Mode provides an explicit **"Override bundled CS2 tracker"** toggle selecting the local plugin folder in place of the bundled CS2 producer while Clipline retains ownership of the GSI listener, bearer token, and config installer.
   - **Reload permission gate:** If a reloaded manifest adds new connectors, executables, or remote image domains, Clipline pauses activation and requires explicit user re-approval.
   - Ships `@clipline/plugin-sdk` `.d.ts` types and a standalone deterministic fixture runner (`clipline-plugin-test`) that replays `.jsonl` telemetry captures against `transform.js`.
2. **Host Image Proxy & Cache (`http://clipline-img.localhost`):**
   - Custom **asynchronous** Tauri URI scheme protocol (`clipline-img`, served as `http://clipline-img.localhost` on WebView2; `tauri.conf.json` `img-src` updated accordingly, removing `ddragon.leagueoflegends.com` and `assets.ppy.sh`).
   - Cache keyed by normalized URL (bounded LRU on disk), validating allowlisted origin, no redirects (`bounded_http`), magic bytes (PNG/JPEG/WebP), byte size cap, and **header-sniffed dimensions** (no full image decode inside the recorder process).
   - **Local-only gallery reads:** Gallery cards read strictly from the local cache (showing graceful fallback on miss) so scrolling never triggers surprise network fetches; images are prefetched/imported at clip save, enrichment, or review open.
   - Serves appropriate CORS headers tested explicitly on Windows WebView2 so timeline CSS masks (`review-timeline.js:608`) load cleanly. Removes Referer/cookies and repeat third-party fetches (note: initial host fetch still contacts the remote CDN from the user's IP).

---

### 6a. Addendum — Developer-Mode GitHub Plugin Install

Developer Mode also installs plugins directly from a public GitHub repository URL (`https://github.com/<owner>/<repo>`). This is a **Developer Mode-only** path: it stays behind the same explicit opt-in toggle as local-folder loading, every install or update performs full **explicit permission approval** (connectors, executables, telemetry sources, remote image origins), permission growth on update re-prompts, and installed plugins keep the permanent **"Unreviewed"** badge. It does not replace the curated signed registry, which still governs any non-Developer-Mode distribution.

- **Identity:** the external CS2 plugin is `clipline_cs2` with `game_key: "cs2"`, keeping the `cs2_gsi` telemetry source, the host-owned `Setup` tab, and the `games.cs2_gsi` settings key distinct. `validate_plugin_id` additionally rejects Windows reserved device names (`con`, `prn`, `aux`, `nul`, `com1`..`com9`, `lpt1`..`lpt9`) so plugin ids are always safe directory and icon-cache file names.
- **Source-bound identity:** an installed record keeps GitHub's immutable numeric `repo_id`, `full_name`, pinned 40-hex `commit_sha`, version, version directory, `content_sha256`, and the approved `PluginPermissionSnapshot`. Fresh installs are default-disabled, and removal deletes `games.plugins.<producer_id>` so a later plugin reusing that id cannot inherit stale `enabled: true` or config.
- **Isolation rests on Boa having no I/O, not on AppContainer.** Untrusted plugin JS still runs only inside `clipline-plugin-host.exe` behind the hardened Boa `Context`: a rejecting `ModuleLoader`, no ambient filesystem or network bindings, host-supplied state, and Job Object + watchdog containment. All GitHub/registry HTTP, zip extraction, and file writes happen host-side in Rust — never in plugin JS. **AppContainer** remains deferred to the signed registry (section 7); it is *not* what makes GitHub-installed Developer Mode plugins safe, so no AppContainer claims are made for this path.

---

### 7. Demand-Gated Expansion (M5 — Only After Real Consumers Exist)

The following capabilities are **explicitly deferred** until real demand justifies their maintenance and security cost:

1. **Generic Enrichment Queue + Host-Owned OAuth/HTTPS Connectors (requires ≥1 real non-osu! cloud-enriched game):**
   - Keep `osu_enrichment.rs` and `osu_api.rs` on their existing hardened worker until a second consumer exists.
   - When extracted, the generic queue must specify: a stable recording/clip identity + source-file identity (surviving rename without path-swap races), durable enqueue before emitting `saved`, applied idempotency key stored in the sidecar result, revalidation on both retry and commit under `gc::lock_clip_mutations`, startup recovery for interrupted rename/commit, host-defined diagnostic error codes (so API error bodies never leak inputs into support bundles), and legacy osu! batch-fetch / retryable-`Failed` parity.
   - Any future OAuth flow must be **host-owned** (binding each secret to one origin and one injection point) so neither client secrets nor exchanged bearer tokens ever enter JS.
2. **Curated Signed Registry & AppContainer (requires ≥2 real external community plugins):**
   - PR-reviewed GitHub index signed with Clipline's minisign key, SHA-256-pinned immutable zips, `clipline_api` range checks, permission disclosure + permission-growth re-approval on update, staged updates with rollback, and AppContainer sandbox with install-dir ACLs. No installs from arbitrary unreviewed URLs.

---

## Phased Rollout Plan

| Milestone | Scope | Exit Gate |
|---|---|---|
| **M1 — Sidecar Safety & Lossless Patching** | Neutral JSON-patch writer & opaque `plugin_data` preservation on all readers in `clipline-events`; neutral checked audio-metadata helper wired into `compilation.rs` mute-safety fix; `ClipGame.queue` tolerance; drop opaque/unknown `plugin_data` on trim; ship in **Stable**. | Neutral Ubuntu + Windows tests green; release-blocking "future `plugin_data` + muted audio" fixtures pass across scan, audio selection, trim export, and compilation; legacy League/osu! sidecars untouched. |
| **M2 — Isolated Worker + `plugin_data` v1 + CS2 End-to-End Pilot** | Freeze & ship typed `plugin_data` v1 (with `game_key`/`game_name`, `kinds` table, trim-rebasing); `clipline-plugin-host.exe` (Boa with rejecting loader, determinism, startup+step watchdog, Job Object + per-core CPU cap + bounded JSONL + circuit breaker); typed host CS2 GSI listener & config writer; bundled CS2 plugin + minimal review/card rendering + tray snapshot replay; Windows benchmarks. | All M2 quantitative gates pass (installer size, RAM, latency, 0 frame drops including spinning-plugin test); CS2 fixtures (out-of-order phases, heartbeat dupes, missing delta baseline, spectator switch, overlapping replay saves with pending-cutoff & ongoing interval clamping, multi-match boundary, 8 MiB budget + bookmark, standalone uninstalled clip attribution in Library & Cloud) pass. |
| **M3 — Generic Host UI Contracts (League & osu! Parity)** | Unify all 6 UI slots; native action bindings for osu! settings; move League & osu! UI onto generic contracts; remove all hardcoded League/osu! UI branches. | Full League & osu! parity fixtures (kill feed, assisted kill, group rail reorder, replay/unknown gate, osu! title fallback & API plays, save-before-test, blank secret, uninstall review/search). |
| **M4 — Developer Mode + Image Proxy** | Local folder plugin loader with validated `assets/` registry, CS2 bundled-producer override, reload + permission re-approval; `@clipline/plugin-sdk` + `clipline-plugin-test` fixture runner; `http://clipline-img.localhost` async proxy cache with WebView2 CSS-mask CORS test. | External volunteer overrides CS2 locally and verifies a live GSI POST through replay save without rebuilding Clipline; out-of-root/reparse `asset:` probes degrade to glyph fallback; gallery loads offline with zero third-party CSP entries. |
| **M5 — Demand-Gated Expansion** | Generic enrichment queue + host-owned OAuth/HTTPS (when 2nd cloud-enriched game exists); AppContainer + minisign-signed curated registry (when ≥2 external plugins exist). | Triggered only by real community demand. |

---

## Verification Matrix

- **Neutral CI (`clipline-events`, `clipline-plugin-protocol`, `clipline-plugin-runtime` — runs on Ubuntu & Windows):**
  - Universal lenient `plugin_data` parsing (unknown `schema_version` / malformed JSON never breaks sidecar parse) and JSON-patch preservation of unknown top-level and nested keys (`bookmarks[].label`, opaque `plugin_data`) across audio-selection, osu!-plays, and session-metadata updates.
  - Checked audio-metadata extraction helper: missing sidecar vs. future `plugin_data` with `selected_audio_track_ids: []` vs. corrupt JSON.
  - `ClipGame.queue` unknown category tolerance.
  - Trim projection (`clipline-events`): keyframe alignment, half-open points, closed/open intervals, `include_markers: false`, unknown/opaque `plugin_data` dropped, `game_key`/`game_name` preserved on marker-inclusive trim, `has_marker_sidecar_content`.
  - Recording-timeline projection: overlapping replay saves, save-time `cutoff_seq` flush / `partial: true` on timeout, ongoing open interval retained across buffer pruning and clamped to `[start, clip_end]` with `estimated: true`, multi-match boundary using match active at `end_s`, 8 MiB sidecar budget reserving bookmarks/audio metadata, `telemetry_dropped` recovery.
  - Boa runner (`clipline-plugin-runtime`) + CS2 `.jsonl` fixtures (out-of-order phases, spectator target-switching, heartbeat duplicates, missing delta baseline, round boundaries) with random worker respawn verifying determinism and rejecting `ModuleLoader` blocking file `import`.
  - Wire-protocol framing fuzz/edge cases (oversized line before `\n`, invalid UTF-8, truncated reply, mismatched `req_id`/`session_generation`).
- **Windows Integration Tests (`clipline-app`):**
  - End-to-end compilation, scan, audio selection, and trim export against "future `plugin_data` + `selected_audio_track_ids: []`" fixtures; standalone interval-only clip moved away from `clipline-session.json` after plugin uninstall resolves `game_key`/`game_name` in both `library/scan.rs` and `cloud/upload_request.rs`.
  - Job Object & watchdog: kill & respawn on top-level init stall (never reports ready), step infinite loop, OOM, and blocked-stdin worker without dropping capture frames; per-core CPU cap verified under spinning-plugin recording stress test; crash-loop breaker trips cleanly; fail-closed behavior if sandbox setup fails.
  - CS2 config installer: Steam dir resolution, reparse rejection, atomic replace, drift detection, cleanup only of unchanged Clipline file, `Origin` header rejection, `auth` token stripping.
  - Developer Mode: CS2 local-producer override delivering a volunteer-authored marker from a live GSI POST through replay save; local `asset:` loader rejecting `..` and Windows reparse points.
  - Tray WebView2 destroy/recreate cycle (cold tray startup, session end while hidden, empty snapshot clearing stale UI).
  - M3/M4 real WebView2 verification: `http://clipline-img.localhost` CSP, ordinary `<img>` loads, timeline CSS masks (`CORS`), uninstall/offline review & search of an interval-only clip.

---

## Non-Goals

- Executing plugin HTML, CSS, SVG, or JavaScript in the main WebView2 (any future sandboxed `<iframe>` escape hatch requires a separate design and a verified hostile IPC-isolation test on WebView2).
- Exposing raw filesystem access, raw process command lines, game memory reads, or raw secret/OAuth token values to plugin code.
- Rewriting League of Legends or osu! Rust adapters into JavaScript.
- Multi-clip timeline merging in compilations (`library/compilation.rs`).
- Arbitrary unreviewed URL/npm plugin installs for end users.
