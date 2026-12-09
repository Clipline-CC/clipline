# Flexible Game Tracker Plugin Platform Design

**Date:** 2026-12-08  
**Status:** Approved (v2 — revised after Opus 5.5 review)  
**Builds on:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (M1–M4 + §6a GitHub Developer Mode installer)

## Goal

Expand Clipline's shipped M1–M4 plugin system — which today only allows third-party authors to build alternative **Counter-Strike 2** plugins (`telemetry_source: "cs2_gsi"`) — into a **flexible, multi-game plugin platform** where community authors and first-party integrations can track real PC games (Dota 2, Deadlock, Minecraft, Rocket League, WoW, Path of Exile, FFXIV, Valorant, etc.) without forking Clipline, writing Rust per game where generic connectors suffice, or compromising anti-cheat safety.

### Core Principle (Unchanged)

> **Community code derives structured data; Clipline owns all I/O, frame access, and UI rendering.**

- Zero DLL injection, zero game memory reads, zero raw sockets/filesystem/secrets in JS, zero third-party JS in WebView2, zero capture-loop stalls.
- **Backward compatibility (honest boundary):** Existing `clipline-plugin-cs2` manifests (`telemetry_source: "cs2_gsi"`) continue to work unchanged. On `plugin_data` v1 sidecars, **≤1.0.16 clients drop unknown fields on trim/budget-fit** because `crop_plugin_data_v1` and `fit_plugin_data_to_budget` rebuild typed structs; P1 therefore adds `#[serde(flatten)] extra` passthrough maps first so **P1+ readers preserve future additive fields** across trim and budget-fit. Post-match enrichment must never assume `match_id` survives a trim performed by a ≤1.0.16 client.

---

## Threat Model & Trust Boundaries

- **Loopback tokens:** Per-plugin loopback bearer tokens protect against **browsers, DNS rebinding, and other OS users**. They do **not** protect against arbitrary processes running as the **same Windows user**, which can read `settings.json`. Support bundles (`app/support.rs::safe_settings`) remain strict allowlists so connector tokens and user log paths are never exported.
- **Data exfiltration boundary:** Even with zero network access in Boa JS, any text a plugin emits into marker labels, badges, metadata, or `card.search_text` is persisted into `.markers.json` and may be uploaded if the user shares a clip to Clipline Cloud. Therefore every connector (`log_file_tail`, future `loopback_http_poll`) must restrict inputs at the host boundary (required line-prefix allowlists, fixed-function secret/PUUID redaction, loopback-port denylists) before bytes ever reach `step()`.
- **Reserved `game_key` boundary:** Local plugins (`PluginTrust::LocalUnreviewed`) can spoof built-in code paths (`osu_enrichment.rs` gates on `session_game_id() == "osu"`; League Library/Cloud buckets gate on `"league_of_legends"`) unless `game_key` is pinned. P1 forbids all `RESERVED_BUILT_IN_IDS` as `game_key` for `LocalUnreviewed` except explicit host-enforced pins:
  - `cs2`: requires canonical `cs2_gsi` telemetry AND `cs2.exe` in `executable_names`.
  - `valorant`: requires exact `executable_names == ["VALORANT-Win64-Shipping.exe"]` (case-insensitive).

---

## Architecture: Three Focused Milestones (P1 → P3) + Demand-Gated Follow-Ons

### Milestone P1 — Protocol, Timing, Sidecar, Images & Security Guards (Foundation)

Ships **zero new connectors** — hardens every shared invariant first so P2/P3 cannot introduce regressions or security bypasses:

1. **Atomic ingress clock & millisecond `now_unix_ms` (P1.1):**
   - Replace all three `unix_now_i64() * 1000` call sites (`plugin_driver.rs:119, 795, 1390`) with true millisecond `SystemTime` precision (`unix_now_ms_i64()`).
   - Capture an atomic `(Instant, SystemTime)` pair at ingress (`cs2_gsi.rs` before/at receipt, not on the downstream router thread) and carry both through `PluginIngressHandle` so monotonic recording time and wall-clock time never drift apart across parse/queue delays.

2. **Unified op-conversion & non-destructive `UpsertMarker` refinement (P1.2):**
   - Merge the two duplicate `StepOutputOp` → `PluginLogOp` conversion paths (`crates/clipline-plugin-protocol/src/messages.rs::into_log_op` and `apps/clipline-app/src/plugin_driver.rs::convert_step_outputs`) into one canonical helper before extending fields.
   - Update `StepOutputOp::UpsertMarker` / `PluginMarkerUpsert`:
     - `importance: Option<u8>` and `involves_local_player: Option<bool>` (with `#[serde(default)]`).
     - Document explicitly: JSON `null` / omitted parses as `None` and means **preserve** on update (unlike `FieldUpdate` fields where `null` means clear); on insert they default to `0` and `false`.
     - **Lookup across all retained matches** (not only the active match via `ensure_active_match`) so refining a marker right after `StartMatch` updates in place instead of inserting a duplicate.
     - Compute effective `t_s` **after** lookup: on update, omitted `t_recording_s` preserves `existing.t_s`; check `retained_from_s` only against the effective `t_s` (and if an update omits `t_recording_s` and matches no retained id — e.g. already pruned — it still inserts at `obs_recording_s` as today; documented explicitly).
     - `kind` (marker) and `title` (interval) remain required on wire; documented as intentional.
     - Run external `clipline-plugin-cs2` golden fixtures against the updated host to verify zero regressions.

3. **Additive `PluginDataV1` fields & `extra` passthrough (P1.3):**
   - Add `#[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")] pub extra: BTreeMap<String, serde_json::Value>` on `PluginDataV1`, `PluginMarker`, and `PluginInterval` so P1+ readers preserve unknown additive fields across `crop_plugin_data_v1` and `fit_plugin_data_to_budget`.
   - Add optional fields under `schema_version: 1`:
     - `PluginDataV1.recording_start_unix_ms: Option<i64>` (host-stamped on projection for **both** replay and full-session saves as `session_start_unix_ms + round(start_s * 1000)`).
     - `PluginDataV1.match_id: Option<String>` (settable via `UpdateSnapshot`).
     - `PluginMarker.estimated: bool` (`#[serde(default, skip_serializing_if = "is_false")]`, settable via `UpsertMarker.estimated: Option<bool>`).
   - `crop_plugin_data_v1`: advances `recording_start_unix_ms` by `round(aligned_start_s * 1000)`, preserves `match_id` and `extra`, and **does NOT set `estimated = true` on trim-clamped intervals** (preserving parity with live projection and avoiding false `"incomplete"` badges).

4. **Per-clip `images` dictionary & rich plugin event-rail icons (P1.4):**
   - To avoid duplicating up to ~680 KiB of inline base64 `asset:` data URLs across 2,000 markers, add a deduplicated per-clip image table on `PluginDataV1`:
     - `PluginDataV1.images: BTreeMap<String, String>` (`key -> raw image_ref`, capped at e.g. `128` entries per clip, populated via `StepOutputOp::DefineImage { id, image_ref }`).
     - `PluginMarker.image_key: Option<String>` and `PluginMarker.target_image_key: Option<String>` (resolved once through `PluginDataV1.images`, trimmed to referenced keys on `crop_plugin_data_v1`).
   - Wire all three Rust boundaries:
     - Authoritative resolution & sanitization in `apps/clipline-app/src/library/scan.rs` (`sanitize_plugin_data_v1_with_cache`).
     - Prefetch collection in `apps/clipline-app/src/image_proxy.rs` (plus removed-plugin cache-only fallback tests).
     - Event-rail row rendering in `apps/clipline-app/ui/player-core.js` + `ui/library-rails.js` (also complementing existing `presentation.event_rail.actor_icons`), degrading cleanly to category glyphs when missing/uninstalled.

5. **Canonical telemetry accessor, reserved `game_key` policy & version gate (P1.5):**
   - Pure refactor first: introduce `manifest.telemetry() -> CanonicalTelemetry` and route **every** CS2 guard (`manifest.rs`, `dev_plugins.rs`, `game_plugins.rs`, `plugin_driver.rs`) through it so future connector syntax can never bypass `replays_only`, `game_key`, or `cs2.exe` checks.
   - Enforce the reserved `game_key` policy for `LocalUnreviewed` plugins (forbid `RESERVED_BUILT_IN_IDS` except explicit `cs2` and `valorant` pins).
   - Add optional `min_clipline_version: Option<String>` to `WorkerPluginManifest` (validated semver check against `env!("CARGO_PKG_VERSION")`) so manifests requiring P2+ features fail closed with a clear diagnostic on older Clipline versions instead of silently ignoring unknown fields.
   - Preserve `telemetry_source: String` in `PluginPermissionSnapshotWireOwned` (using a canonical display string for future connectors) and test round-trip / downgrade loading against a ≤1.0.16-shaped `settings.json`.

6. **SDK & author docs cleanup (P1.6):**
   - Update `sdk/plugin-sdk/index.d.ts` and `sdk/plugin-sdk/README.md` with P1 fields/semantics and remove stale `Override bundled CS2 tracker` and `apps/clipline-app/plugin-seeds/cs2` references.
   - *(Optional separate follow-up P1.7)*: Publishing standalone `clipline-plugin-test.exe` in GitHub releases requires updating the 7-asset verification checks in `.github/workflows/{nightly,stable}.yml`, `docs/release-updates.md`, and signing — keep isolated from P1.1–P1.6.

---

### Milestone P2 — Two High-Demand Host Connectors + Per-Source Watermarks

Ship **one connector per plugin** via a single typed `"telemetry": { "type": "...", ... }` object on `WorkerPluginManifest`, keeping legacy `"telemetry_source": "cs2_gsi"` as backward-compatible sugar (reject manifests specifying both; never allow expressing `cs2_gsi` via the generic form with a diverging permission snapshot).

Defer `loopback_http_poll` (noting required loopback-SSRF mitigations: GET-only, no custom headers/auth, literal `127.0.0.1`, JSON content-type, deny Clipline & Riot/LCU lockfile ports, approval-card port disclosure) and `window_title_stream` until real plugin demand exists. Multi-connector arrays (`connectors: [...]`) remain deferred until a real consumer justifies per-source queues, per-source `telemetry_dropped` flags, and per-source watermarks.

1. **Per-source watermarks (replaces fixed `save_linger_ms`):**
   - Each telemetry source reports watermark `W` (*"all observations up to recording time `W` have been accepted"*):
     - `loopback_http_push` / `cs2_gsi`: `W = now`
     - `log_file_tail`: `W = recording time when the latest read reached EOF`
     - future `visual_roi_events`: `W = QPC-mapped recording time of the latest evaluated frame`
   - A pending save `[start_s, end_s)` resolves when `W >= end_s` **and** all accepted sequence numbers before that watermark have been stepped, OR when the bounded flush deadline expires (setting `partial: true`).
   - Fix the driver/finalizer deadline coupling (`DEFAULT_SAVE_FLUSH_DEADLINE` is currently shared by both `plugin_driver` and `SaveFinalizer::recv_timeout`, which starts later) so the finalizer timeout always exceeds the driver flush budget, and document explicit session-end shutdown resolution (force-drain remaining queue up to a short shutdown budget without hanging exit).
   - Projection continues filtering strictly by final marker `t_s ∈ [start_s, end_s)`.

2. **Connector A — `loopback_http_push` (One Shared Host Listener):**
   - **Unlocks:** Dota 2 GSI, Deadlock GSI, Minecraft Fabric/Forge mods, Rocket League BakkesMod, FFXIV Dalamud/ACT, sim racers, community mod webhooks.
   - **Shared host listener:** Rather than binding N always-open ports and N router threads for N plugins, run **one shared host listener** (`127.0.0.1:<shared_port>`, persisted in `settings.games.plugin_http_push`) routing `POST /p/<producer_id>` with per-plugin 256-bit bearer tokens (`body_token` with declared JSON Pointer path, stripped before forwarding, or `bearer_header`). CS2 keeps its dedicated `Cs2GsiHost` listener and typed `.cfg` installer unchanged.
   - Enforces `POST`-only, loopback `Host`, rejects `Origin`, body/rate caps, and per-connector `ack_unauthorized_200` (default `false`; `true` for Valve GSI clients that storm-retry on 401).
   - Reserves host-injected tab ID `HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID` (`"plugin_connection"`) in `presentation.rs` so plugin manifests cannot spoof it.

3. **Connector B — `log_file_tail` (Batched, Share-Delete, Prefix-Allowlisted):**
   - **Unlocks:** WoW (`WoWCombatLog*.txt`), Path of Exile (`Client.txt`), Minecraft (`latest.log`), Source/UE console logs, FFXIV, Valorant (`ShooterGame.log` map/session state).
   - **Safe discovery + explicit confirm:** Manifest declares `known_locations` using a closed host enum `{ root: "local_appdata" | "appdata" | "documents" | "steam_library", rel: "...", filename_glob: "..." }` — never raw paths. Host resolves candidates (reusing `game_discovery` for Steam), checks every segment for symlinks/reparse points, and shows the resolved path in a host-injected reserved **Log Source** tab (`HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID = "plugin_log_source"`) for one-click user confirmation, with manual browse fallback.
   - **Windows file-sharing discipline:** Open strictly read-only with **`FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`** so Clipline's handle never blocks a game from rotating or deleting its own log file! Handle rotation/truncation cleanly, explicitly handle or reject UTF-16 logs, and define start position (EOF with optional bounded backscan of the last 64 KiB on session start to catch map-load lines written before window match).
   - **Required `line_prefixes` allowlist & batching:** Manifest **must** declare non-empty literal `line_prefixes` (1..=16 entries) so non-matching lines (PUUID/entitlement tokens, player chat) never enter the worker; host also runs fixed-function (non-regex, ReDoS-free) token/PUUID redaction before forwarding. Deliver **batched** payloads `{ "lines": [...] }` (≤ 256 lines or ≤ 64 KiB per step, ≤ 10 Hz) so high-volume logs like WoW raid combat logs do not saturate IPC or trigger constant `telemetry_dropped`.

4. **Permission snapshot & diff:**
   - Any change to canonical telemetry spec (`type`, auth mode, `line_prefixes`, `known_locations`) sets `requires_approval = true` (no fragile widening/narrowing lattice; `shrunk` stays executables/origins only).

---

### Milestone P3 — Visual HUD Detection: Offline Spike First (`P3.0`), Then Narrow Host Implementation

Be candid: *"zero Rust per visual-only game"* is a **goal, not a guarantee** — HDR/scRGB frames, HUD scale settings, colorblind modes, spectating, and window vs. monitor content rects make visual HUD detection inherently higher-risk than text/HTTP telemetry.

1. **P3.0 — Offline Evaluation Spike (Go / No-Go Gate, run in parallel with P2):**
   - Build a small offline evaluator (decoding recorded Clipline Valorant `.mp4` clips via external FFmpeg) measuring precision and recall for:
     1. Own-player highlighted top-right killfeed row
     2. Spike planted indicator
     3. Round start / end banners
   - Test across HUD scales, enemy highlight colorblind presets (including yellow), SDR vs. HDR/FP16, and spectating/post-death states.
   - **Bonus:** This offline harness doubles as `clipline-plugin-test --replay-mp4` for future visual plugin authors.
   - **Go/No-Go gate:** Do **not** build the D3D11 capture tap or freeze a declarative ROI manifest schema until the spike hits target precision/recall on real footage.
   - Check Riot's third-party developer policy for screen-derived match markers before investing in the live Valorant pilot.

2. **P3.1 / P3.2 — Live Capture Tap & Proven Primitives (Only After P3.0 Passes):**
   - Ship only the primitives P3.0 proves (`template_match` + `color_band_ratio`; drop speculative `digit_strip` and 6 anchor modes until proven; extract a declarative schema once a **second** visual-only game reuses them).
   - **D3D11 capture-thread discipline:**
     - Timestamp captured frames using **WGC `SystemRelativeTime` (QPC)** mapped into the `session_t0` `Instant` domain — **never** cadenced PTS (which runs ~0.5% fast on static content).
     - Perform `CopySubresourceRegion` and `Map(D3D11_MAP_FLAG_DO_NOT_WAIT)` strictly on the capture-owning thread (measuring `ID3D11Multithread` lock contention with MFT encode on real hardware), then run CPU evaluation off-thread.
     - Rebuild the staging ring on `StartupResize` and device-lost; explicitly handle or refuse HDR/FP16 capture surfaces.
     - Run full local (non-CI) Windows WGC/MFT device tests + 60 fps zero-drop stress test on the dev machine.

---

### Demand-Gated Follow-Ons (Out of Scope for P1–P3)

- **`loopback_http_poll` & `window_title_stream`** (add when real plugins demand them, with loopback-SSRF mitigations documented above).
- **Opt-in `RequestReplaySave` (Auto-Clip)** with explicit per-plugin user toggle (default off) + host cooldown.
- **Match-Armed `FullSession` Recording** (upgrading `StartMatch`/`EndMatch` from folder relabeling to true match-gated recording).
- **M5 Signed Curated Registry + AppContainer + Generic Post-Save Enrichment Queue** (with host-owned OAuth/HTTPS for Riot RSO `VAL-MATCH-V1` aligned via killfeed inter-kill gap matching, `osu!`, OpenDota, FFLogs).
