# Plugin System M4 — Developer Mode & Host Image Proxy Implementation Plan

> **For agentic workers:** Follow TDD strictly (failing test first, then minimal implementation). Keep checkboxes unticked (repo convention). Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings` before pushing each slice. Never run `cargo fmt -p clipline-app`.
>
> **Release ordering reminder (from `handoff.md`):** Publish a Stable release containing M1 before cutting any Nightly or Stable release that includes M2/M3/M4.

**Goal:** Enable pilot plugin authors to build, test, and run local plugin folders (including overriding the bundled CS2 tracker without rebuilding Clipline) with strict host-assigned provenance, handle-anchored load-time asset snapshotting, durable permission-approval transitions, safe recorder handover, and bounded worker `console.*` + stderr logs; extract neutral manifest validation into `clipline-plugin-protocol` and ship `@clipline/plugin-sdk` + deterministic `clipline-plugin-test`; and route all remote game artwork through a per-producer-scoped asynchronous `clipline-img` (`http://clipline-img.localhost`) disk LRU cache with local-only gallery reads, safe CSS-mask error fallback, cold-cache library backfill, and exact zero-third-party CSP `img-src` tokens.

**Spec Reference:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (§4, §6 Developer Mode & Host Image Proxy, Phased Rollout M4, Verification Matrix).

**Baseline:** `develop` at `10592d3f` (M1, M2, and M3 Slices 1–6 merged and green).

---

## Architectural Guardrails (Inherited + M4-Specific)

1. **Host-assigned provenance (`PluginTrust`) + per-integration capability allowlist (`HostPresentationCapabilities`), never ID-based trust:** Manifest and presentation validation take BOTH an explicit host-assigned `PluginTrust` (`FirstPartyNative`, `BundledFirstParty`, `LocalUnreviewed`) AND a host-assigned per-integration capability allowlist (so League, osu!, and bundled CS2 each receive only their own native workflows/status/bindings, preserving cross-game denial such as bundled CS2 being unable to declare `osu_*`). `LocalUnreviewed` receives an empty capability allowlist and:
   - May **never** claim reserved built-in IDs (`league_of_legends`, `valorant`, `osu`, `cs2`).
   - May **never** declare first-party native workflows (`cs2_gsi_*`, `osu_*`), native status providers, native bindings (`league.*`, `osu.*`, `cs2_gsi.*`), `secret` controls, or the host-reserved `"cs2_gsi"` settings tab ID. Only non-secret `config.*` controls and `https://` `help_link`s are permitted.
   - Always default to `enabled = false` until explicitly enabled (ignoring manifest `default_enabled`), and whenever `cs2.exe` / `cs2_gsi` is active the host enforces `GameRecordingMode::ReplaysOnly` regardless of manifest `recording_mode`.
   - For M4 (where `cs2_gsi` is the sole public worker telemetry connector), `telemetry_source == "cs2_gsi"` requires `game_key == "cs2"` so Cloud/Library attribution cannot spoof another built-in game (and if a local manifest lists additional executables beyond `cs2.exe`, the approval panel explicitly warns that sessions matched on those executables will still be attributed to Counter-Strike 2).
2. **Separated `producer_id` vs `game_key` & isolated settings namespaces:**
   - `GameIdentity` adds an owned `LocalPlugin { producer_id: String, game_key: String }` variant (eliminating `GameIdentity::built_in_plugin(...).expect(...)` panics). `plugin_id()` returns `producer_id`, while `session_game_id()` returns `game_key` (`"cs2"`) for `clipline-session.json` so Library and Cloud attribute clips to CS2 while `.markers.json` `plugin_data.producer_id` and `PluginAssetPolicy` remain isolated under the volunteer's distinct `producer_id`.
   - `ActiveGame` carries the detector's matched `exe_name` (`games.rs:465` -> `runtime.rs:573`) so `Cs2GsiHost` attachment verifies the exact matched basename (`cs2.exe`).
   - `games.plugins.cs2` (bundled) and `games.plugins.<local_producer_id>` (volunteer) stay strictly independent across enable, disable, reload, remove, and ordinary Settings saves. Disabling Developer Mode preserves `games.plugins.<local_producer_id>` for convenient re-enable; removing the local plugin leaves `games.plugins.cs2` and historical sidecars untouched (any orphaned `<local_producer_id>` entry remains inert under the existing uncatalogued-key round-trip rule).
   - Host injects the existing CS2 Setup tab (`id: "cs2_gsi"`), `on_enable_workflow: "cs2_gsi_prompt_on_enable"`, and `row_notice_provider: "cs2_gsi_status"` exactly once onto whichever producer currently owns `cs2.exe`.
3. **Handle-anchored load-time asset snapshotting:** Local folders are canonicalized on selection/load; manifest JSON (<= 256 KiB), entry `transform.js` (<= 1 MiB), and all declared `assets/*` (strictly under the `assets/` subtree, PNG/WebP, 1..=1024², <= 512 KiB each, <= 64 assets, <= 8 MiB aggregate) are opened via handle-anchored no-reparse/no-symlink reads (Windows `FILE_FLAG_OPEN_REPARSE_POINT` + handle verification in `windows/`, Unix `O_NOFOLLOW`, plus root/ancestor/segment reparse rejection) and retained as an immutable in-memory snapshot for the active generation. Post-activation disk edits or deletions do not affect the running generation until explicit Reload.
4. **Durable permission-approval state machine & transactional recorder handover:**
   - Every local activation (including first load, diffed against an empty snapshot) requires approval bound to an immutable staged candidate (`candidate_id`) and a normalized `PluginPermissionSnapshot`. Approval persists to `settings.json` before in-memory activation, with rollback on failure.
   - Registry swaps run through `RuntimeState`'s existing `prepare_settings_restart` / `retire_for_settings` / `finish_prepared_restart` transaction (matching `update_cs2_gsi_with` in `src/app/runtime_control.rs:328-352`) so old GSI ingress stops, in-flight saves finish under their original `PluginProducerMeta`, the old worker retires, the approved generation publishes, stale queued GSI posts cannot attach to the new generation, and redetection runs cleanly.
5. **Hostile worker log isolation:** Worker `console.*` (init + step success + step error) and rolling stderr tail are captured into a generation-scoped bounded ring owned by `RuntimeState` (surviving session exit), never forwarded to `tracing` or support bundles (support diagnostics record only a redacted boolean/ID, never folder paths or log lines), and Dev Mode commands return narrow DTOs that never expose GSI bearer tokens.
6. **Per-producer-scoped image proxy, SSRF/DNS pinning, & local-only gallery reads:**
   - Every remote image proxy URL carries an explicit `scope` (`<producer_id>` or native `"league_of_legends"` / `"osu"`) and cache keys are producer-scoped (`sha256(scope + "\0" + normalized_url)`). A plugin cannot read or fetch another producer's or native CDN's artwork.
   - `mode=cache` (used by gallery cards) performs zero outbound HTTP and returns `404` (`Cache-Control: no-store`) immediately even if a `mode=fetch` for the same URL is in flight. Zero-network-scroll applies to local game artwork (Cloud thumbnails remain on their separate authenticated path).
   - `mode=fetch` checks live per-scope allowlist (also checked on in-flight completion against revocation), rejects caller-supplied `clipline-img` URLs in untrusted fields, validates and pins DNS answers (blocking loopback/private/link-local/IPv4-mapped IPv6 and mixed answers via shared `cloud_upload/direct.rs` helpers), disables proxies/redirects/cookies/Referer, applies a total timeout + `Content-Length` precheck + `bounded_http::response_bytes_limited`, and validates raster headers (PNG/JPEG/WebP, 1..=2048², <= 2 MiB) without full bitmap decode on the recorder thread.
7. **WebView2 CORS, exact CSP tokens, & platform discipline:**
   - `tauri.conf.json` pins `useHttpsScheme` unset, removes third-party `img-src` origins (`https://assets.ppy.sh`, `https://ddragon.leagueoflegends.com`), and allows exact host tokens including `clipline-img: http://clipline-img.localhost`. `clipline-img` unconditionally returns `Access-Control-Allow-Origin: http://tauri.localhost` (without `Vary: Origin`, avoiding cache splits between `<img>` and CSS `mask-image` requests).
   - Neutral manifest/presentation types and validator live in `crates/clipline-plugin-protocol`; neutral crates and app modules stay testable on both Ubuntu and Windows CI; all `unsafe` stays confined to `windows/` modules.

---

## Slice 1 — Neutral Manifest Provenance, Handle-Anchored Local Loader, Dynamic Registry, & Permission Gate

**Objective:** Move manifest/presentation types + `PluginTrust` validation into `clipline-plugin-protocol`, fix `GameIdentity` and multi-executable matching, implement handle-anchored load-time snapshotting and the durable permission-approval state machine, and support dynamic `GameRegistry` swaps with host-injected CS2 Setup UI and backend-owned `GameSettings.dev_plugin`.

### Task 1.1: Neutral manifest/presentation crate move & `PluginTrust` + capability validation
- [ ] **Red (`crates/clipline-plugin-protocol`, `apps/clipline-app/src/game_plugins/tests.rs`):** Add neutral tests verifying:
  - `PresentationManifest::validate(..., PluginTrust, &HostPresentationCapabilities)` authorizes first-party native workflows (`cs2_gsi_*`, `osu_*`), native status providers, native bindings (`league.*`, `osu.*`, `cs2_gsi.*`), and `secret` controls only when BOTH `PluginTrust` is first-party/bundled AND the specific integration's `HostPresentationCapabilities` grants that capability — preserving cross-game denial (e.g., `game_plugins/tests.rs:653`, bundled CS2 cannot declare `osu_*` workflows, League cannot declare `osu_*`).
  - `PluginTrust::LocalUnreviewed` (always given empty `HostPresentationCapabilities`) rejects reserved built-in IDs (`league_of_legends`, `valorant`, `osu`, `cs2`), rejects `"cs2_gsi"` tab ID collisions, rejects all native workflows/status/bindings/secrets, and enforces `game_key == "cs2"` when `telemetry_source == "cs2_gsi"`.
  - `is_valid_host` rejects IP literals, `localhost`, and IPv4-mapped IPv6 literals (`[::ffff:127.0.0.1]`) in `remote_image_origins`.
- [ ] **Green (`crates/clipline-plugin-protocol/src/manifest.rs`, `crates/clipline-plugin-protocol/src/presentation.rs`, `apps/clipline-app/src/game_plugins.rs`, `apps/clipline-app/src/game_plugins/presentation.rs`, `apps/clipline-app/src/plugin_assets.rs`):** Move `WorkerPluginManifest`, `PresentationManifest`, `ManifestRecordingMode` (mapped to `settings::GameRecordingMode`), `PluginTrust`, `HostPresentationCapabilities`, the shared relative-path/URL validators, `is_valid_host`, and the reserved built-in ID list into `clipline-plugin-protocol` with a single owner, and re-export in `clipline-app`.

### Task 1.2: Handle-anchored local folder snapshot & tightened PNG/WebP header validation
- [ ] **Red (`apps/clipline-app/src/plugin_assets.rs`, `apps/clipline-app/src/dev_plugins.rs`):** Add non-`#[cfg(test)]` tests (using `mklink /J` on Windows and symlinks on Unix, skipping cleanly only if OS link creation is denied) verifying:
  - Handle-anchored loader canonicalizes root, rejects symlinks/junctions/reparse points on root, ancestors, intermediate directories, and leaf files, and reads manifest (<= 256 KiB), `transform.js` (<= 1 MiB, UTF-8), and every declared asset under `assets/` only (rejecting paths outside `assets/`, > 512 KiB, > 64 assets, or > 8 MiB aggregate).
  - Shared PNG (`IHDR` >= 29 bytes + valid chunk header) and WebP (RIFF/chunk lengths + `VP8X` canvas consistency + non-animated) validation rejects truncated/malformed files.
  - Once loaded into `PluginAssetSource::Snapshot` (immutable `Arc<HashMap<String, ValidatedAsset>>`), modifying or deleting the source folder on disk does NOT affect asset lookups for the active generation.
  - **Separate assertions:** (a) a bad declared asset in the manifest rejects the candidate at load time; (b) a bad `asset:` reference in a saved `.markers.json` sidecar (e.g. `asset:../secret.png` or undeclared path) degrades to `None` / glyph fallback at read/render time.
- [ ] **Green (`apps/clipline-app/src/windows/`, `apps/clipline-app/src/plugin_assets.rs`, `apps/clipline-app/src/dev_plugins.rs`):** Add handle-anchored no-reparse file open helper (`windows/` module on Windows, `O_NOFOLLOW` on Unix), `read_verified_bytes_under_root(root, rel, max_bytes)`, `PluginAssetSource::Snapshot`, and tightened PNG/WebP sniffing.

### Task 1.3: `GameIdentity::LocalPlugin`, multi-exe matching, host-injected CS2 Setup, & durable permission state machine
- [ ] **Red (`apps/clipline-app/src/dev_plugins.rs`, `apps/clipline-app/src/game_plugins/tests.rs`, `apps/clipline-app/src/games.rs`, `apps/clipline-app/src/settings/games.rs`, `apps/clipline-app/src/settings/persistence.rs`):** Add tests covering:
  - **Identity & detection:** `GameIdentity::LocalPlugin { producer_id, game_key }` works through `detect_built_in_game_from_windows` -> `built_in_game_still_configured` -> `ActiveGame` (carrying matched `exe_name`) -> `write_session_game_meta` without panicking; `clipline-session.json` records `game_key` (`"cs2"`) and `game_name` while `.markers.json` carries the distinct `producer_id`; `WindowMatchRule` (extended compatibly so existing native League/osu! JSON `exe_name` still parses) matches **every** approved entry in `executable_names` (tested with `cs2.exe` second in the list).
  - **Host-injected CS2 Setup & overrides:**
    - Without `override_bundled_cs2`, a local plugin claiming `cs2.exe` is rejected.
    - With `override_bundled_cs2 == true`, the local plugin replaces bundled CS2 as `cs2.exe` owner (`unreviewed_local == true`), receives host-injected CS2 Setup tab (`id: "cs2_gsi"`), `on_enable_workflow: "cs2_gsi_prompt_on_enable"`, and `row_notice_provider: "cs2_gsi_status"` exactly once, forces `GameRecordingMode::ReplaysOnly`, defaults to `enabled = false` regardless of manifest `default_enabled`, and keeps `games.plugins.cs2` and `games.plugins.<local_id>` isolated.
    - `Cs2GsiHost::sync_from_settings` respects the active `cs2.exe` owner's effective `plugin.settings(&settings).enabled` (never treating missing settings keys as enabled).
  - **Permission-approval state table:** Test all transitions:
    1. First load (`approved: None`) -> `PendingApproval { candidate_id, diff }` listing initial grants (never auto-activates).
    2. `approve(candidate_id)` with exact staged candidate -> persists before activation; stale `candidate_id` rejected; persistence failure rolls back without activating.
    3. Reload with identical or shrunk normalized permissions (`canonical_folder_path`, `producer_id`, `game_key`, `game_name`, `telemetry_source`, `executable_names`, `remote_image_origins`, `recording_mode`, `override_bundled_cs2` — case/`:443` normalized) -> auto-activates AND persists shrunk baseline so later regrowth prompts; validates encoded `Init` frame (`<= 2 MiB`) against candidate bundle + actual saved `games.plugins.<local_id>.config`.
    4. Reload with grown permissions or changed folder/identity/override -> pauses in `PendingApproval` without activating new code; **Dismiss** deactivates the pending unapproved reload and restores bundled CS2 cleanly.
    5. Startup hydration (fallible, no `.expect`) + `settings.json.bak` recovery: re-loads folder, re-runs permission gate against persisted snapshot, re-validates persisted `config`, and degrades cleanly to bundled CS2 + error state if folder is missing, corrupt, or grew beyond persisted approval. **Backup recovery rule:** whenever settings load falls back to `settings.json.bak` (`recovered_from_backup`), preserve preferences (`enabled`/`folder`/`override_bundled_cs2`) for inspection but invalidate `approved_permissions` so startup enters `PendingApproval` and NEVER resurrects a previously revoked/disabled local approval! Test disable/remove followed by recovery from the older approved backup.
  - **Settings plumbing:** `GameSettings.dev_plugin` wired through both deserializers (`src/settings/games.rs:340-361`, `:410-464`), all struct literals (`src/games.rs`, `src/app/runtime.rs`), lenient persistence fallback, and `preserve_backend_owned_settings_fields` (`src/app/runtime_types.rs:219-232`). Isolate mutable-registry tests from default-registry tests so parallel test execution cannot cross-contaminate.
- [ ] **Green (`apps/clipline-app/src/game_identity.rs`, `src/games.rs`, `src/service/session.rs`, `src/game_plugins.rs`, `src/dev_plugins.rs`, `src/settings/games.rs`, `src/settings/persistence.rs`, `src/app/runtime_types.rs`, `src/app/runtime.rs`):** Implement `GameIdentity::LocalPlugin`, multi-exe `WindowMatchRule`, host-injected CS2 Setup presentation, `PluginPermissionSnapshot` + `DevPluginManager` state machine, `replace_registry`, `unreviewed_local`, and `DeveloperPluginSettings`.

### Task 1.4: Verify Slice 1 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 2 — Worker `console.*` + Rolling Stderr Capture, Transactional Handover, Dev Mode Commands, & UI

**Objective:** Surface real init/step/error `console.*` entries and rolling stderr into a `RuntimeState`-owned bounded ring, execute live registry swaps through the recorder settings transaction with generation-checked GSI handover, verify production detection -> recording -> live GSI POST -> save + overlapping reload on Windows, and build the modular Developer Mode Settings UI.

### Task 2.1: Protocol `Ready`/init `Error` console capture, supervisor surfacing, & `RuntimeState`-owned `PluginLogBuffer`
- [ ] **Red (`crates/clipline-plugin-protocol`, `crates/clipline-plugin-runtime`, `crates/clipline-plugin-host`, `apps/clipline-app/src/plugin_driver.rs`):** Add tests verifying:
  - `WorkerMessage::Ready` (`crates/clipline-plugin-protocol/src/messages.rs:75-80`) carries `#[serde(default)] console: Vec<ConsoleEntry>`; init-time `console.log/warn/error` is preserved on both `Ready` and init `Error` frames instead of cleared.
  - `PluginSupervisor` surfaces `Error.console` on failed steps and maintains a true rolling 64 KiB tail for worker stderr (retaining the *last* 64 KiB, not the first, handling long unterminated lines).
  - `PluginLogBuffer` (owned by `RuntimeState`, surviving driver-thread exit/respawn) stores a generation-scoped bounded ring (200 lines / 64 KiB total, UTF-8 boundary safe), captures real `console.log` followed by a thrown JS exception, respects `clear()` watermark so old lines cannot reappear, and NEVER writes log lines to `tracing` or support bundles.
- [ ] **Green (`crates/clipline-plugin-protocol/src/messages.rs`, `crates/clipline-plugin-runtime/src/engine.rs`, `crates/clipline-plugin-host/src/main.rs`, `crates/clipline-plugin-host/src/supervisor.rs`, `apps/clipline-app/src/plugin_driver.rs`):** Implement protocol `Ready.console`, init/step `Error.console` propagation, rolling stderr tail, and `PluginLogBuffer`.

### Task 2.2: Transactional recorder handover, Dev Mode commands, & production E2E tests
- [ ] **Red (`apps/clipline-app/src/plugin_driver/tests.rs`, `apps/clipline-app/src/app/dev_plugins_cmd.rs`):** Add tests verifying:
  - **GSI attachment & handover:** `Cs2GsiHost` attaches only when matched exe is `cs2.exe` and `telemetry_source == "cs2_gsi"`, stamping queued posts with the consumer generation so a pre-swap post cannot deliver to a post-swap generation.
  - **Transactional swap:** Enable/Disable Dev Mode, Approve, Reload, Override toggle, and Remove route through `prepare_settings_restart` / `retire_for_settings` / `finish_prepared_restart` (persist-then-commit with rollback on failure, matching `update_cs2_gsi_with`), finishing pending saves under their original `PluginProducerMeta`, retiring the old worker, committing the new registry, syncing `Cs2GsiHost`, and emitting catalog/review-refresh events. Test overlapping in-flight save + queued GSI post during reload, plus concurrent Settings save + stale approval rejection.
  - **Narrow DTOs & support diagnostics:** Dev Mode commands never leak GSI bearer tokens; support diagnostics omit folder paths and worker logs (recording only non-sensitive dev-mode status).
  - **Windows production E2E test (`#[cfg(windows)]`):** Exercise real detector -> recorder (`ActiveGame.exe_name`) -> live authenticated GSI POST -> replay save with a distinct local `producer_id`, `game_key: "cs2"`, `cs2.exe` second in `executable_names`, and `override_bundled_cs2 = true`: assert saved `clipline-session.json` has `"id": "cs2"`, saved `.markers.json` carries custom marker + distinct `producer_id` + snapshotted `asset:` icon, and first-time CS2 Setup + restore-bundled-CS2 flows succeed (reusing the existing `find_built_worker_exe()` test helper at `src/plugin_driver/tests.rs:53-60` intentionally).
- [ ] **Green (`apps/clipline-app/src/plugin_driver.rs`, `src/app/dev_plugins_cmd.rs`, `src/app/setup.rs`, `src/app/runtime.rs`, `src/app/settings_txn.rs`):** Register Tauri commands (`get_dev_plugin_state`, `set_dev_mode_enabled`, `browse_dev_plugin_folder`, `load_dev_plugin_folder`, `reload_dev_plugin`, `approve_dev_plugin_permissions`, `dismiss_dev_plugin_approval`, `set_dev_override_bundled_cs2`, `remove_dev_plugin`, `get_dev_plugin_logs`, `clear_dev_plugin_logs`), fallible startup hydration, and transactional handover.

### Task 2.3: Modular Developer Mode UI (`ui/settings-dev-plugins.js`) & permanent "Unreviewed local plugin" badge
- [ ] **Red (`apps/clipline-app/tests/ui_contract.rs`):** Add Boa + DOM-stub behavioral tests verifying:
  - Supported Games row and plugin Settings dialog header render a permanent **"Unreviewed local plugin"** badge whenever `plugin.unreviewed_local === true` (never on built-ins/bundled CS2).
  - Opt-in Developer Mode panel (implemented in `ui/settings-dev-plugins.js`, keyed off `dev_plugin` / `unreviewed_local` state — keeping `m3_dead_branch_architecture_guard` 100% intact with zero `plugin.id === "cs2"` checks!) exposes: Enable toggle, folder picker, **"Override bundled CS2 tracker"** toggle, **Reload** button, permission-approval panel displaying exact initial/added permissions with **Approve & activate** (passing `candidate_id`) / **Dismiss**, **Remove**, and bounded worker log viewer (**Refresh** / **Clear**).
  - Host-injected CS2 Setup tab renders inside the overriding local plugin's Settings dialog alongside the local plugin's own non-secret `config.*` controls.
  - Registry-change event clears stale Review detail and refreshes plugin catalog cleanly.
- [ ] **Green (`ui/index.html`, `ui/settings-dev-plugins.js`, `ui/settings-game-plugins.js`, `ui/settings.js`, `ui/review-player.js`, `ui/styles.css`):** Implement the badge, modular Dev Mode panel, and catalog/review invalidation using existing theme tokens and explicit `[hidden] { display: none; }`.

### Task 2.4: Verify Slice 2 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 3 — `@clipline/plugin-sdk` Types & Deterministic `clipline-plugin-test` Fixture Runner

**Objective:** Ship accurate zero-build TypeScript definitions (`@clipline/plugin-sdk`) verified against neutral `clipline-plugin-protocol` types, and a standalone cross-platform CLI runner (`clipline-plugin-test`) that replays `.jsonl` telemetry captures through the exact `PluginRuntime` + `PluginMarkerLog` + `fit_plugin_data_to_budget` pipeline.

**M4 Pilot Distribution Path:** Volunteers run `cargo run -p clipline-plugin-runtime --bin clipline-plugin-test -- <plugin-dir> <capture.jsonl>` and reference `sdk/plugin-sdk/` (preserving the verified 7-asset release contract in `.github/workflows/nightly.yml` and `stable.yml`); quickstart docs also include a small auth-stripped local `.jsonl` capture recipe and a smoke test that exercises the volunteer quickstart independent of bundled CS2's privileged manifest.

### Task 3.1: `@clipline/plugin-sdk` `.d.ts` contract & protocol parity guard
- [ ] **Red (`crates/clipline-plugin-protocol/tests/sdk_contract.rs`):** Add neutral tests verifying:
  - `sdk/plugin-sdk/package.json` is valid JSON with SPDX expression `(MIT OR Apache-2.0)`.
  - `sdk/plugin-sdk/index.d.ts` matches real `clipline-plugin-protocol` & `clipline-events` wire contracts: synchronous `createPlugin(ctx)` returning `{ init?(settings), step(prevState, payload, meta) -> { state, outputs } }`, the 3 JS `StepMeta` fields (`obs_recording_s`, `now_unix_ms`, `telemetry_dropped` — verified against `StepInput`), `StepOutputOp` op names with flattened `define_kind`, omitted/`null`/value patch semantics, `MarkerKindDef` (`category: string`), `MetadataGroup` tagged by `kind`, `PresentationManifest` non-privileged control types, and exact code constants (`MAX_STEP_FRAME_BYTES` = 1 MiB, `MAX_INIT_FRAME_BYTES` = 2 MiB).
  - Serialized parity fixtures validate both bundled CS2's privileged manifest (`PluginTrust::BundledFirstParty`) and the volunteer quickstart manifest (`PluginTrust::LocalUnreviewed`).
- [ ] **Green (`sdk/plugin-sdk/package.json`, `sdk/plugin-sdk/index.d.ts`, `sdk/plugin-sdk/README.md`):** Author accurate TypeScript declarations and concise volunteer quickstart README (including auth-stripped `.jsonl` capture guidance).

### Task 3.2: Standalone deterministic `clipline-plugin-test` binary
- [ ] **Red (`crates/clipline-plugin-runtime/tests/cli_runner.rs`):** Add neutral integration tests invoking the compiled `clipline-plugin-test` binary against bundled `apps/clipline-app/plugin-seeds/cs2/` + `casual-round.jsonl` and a non-privileged volunteer fixture:
  - Validates the plugin folder manifest via neutral `clipline_plugin_protocol` validator (`PluginTrust::LocalUnreviewed` by default, with `--bundled` for testing bundled seeds).
  - Defines deterministic `.jsonl` timing: reads optional per-line `ts_ms`/`obs_recording_s`/`now_unix_ms` or synthesizes deterministic clock (`t0 + index * step_ms`) + monotonic `step_seq` (matching `tests/cs2_fixtures.rs:90-91`).
  - Default human summary prints marker/interval/facet counts, card summary, init + step console output, and sidecar byte budget (using `fit_plugin_data_to_budget` on a full `ClipMarkers` envelope).
  - `--json` emits deterministic `PluginDataV1` JSON; `--respawn-every N` runs fresh-context replay carrying `state_json`, `rng_seed`, and monotonic `req_id`/`step_seq` (mirroring supervisor continuity) and asserts **both** final `PluginDataV1` JSON AND final carried `state_json` are byte-identical to an uninterrupted run!
  - `--golden <path>` exits 0 on exact match and non-zero with a clear diff on mismatch; `--settings <json>` forwards config to `init(settings)`.
  - Invalid manifest, forbidden `import`, thrown JS exception, or infinite loop (Boa loop-iteration limit stays **enabled** in the in-process runner!) exits non-zero with actionable stderr diagnostics.
- [ ] **Green (`crates/clipline-plugin-runtime/Cargo.toml`, `crates/clipline-plugin-runtime/src/bin/clipline-plugin-test.rs`):** Implement the neutral CLI binary reusing `PluginRuntime::load`, `RuntimeConfig`, `initial_state_json`, `step(StepInput)`, `StepOutputOp::into_log_op`, `PluginMarkerLog`, and `fit_plugin_data_to_budget`.

### Task 3.3: Verify Slice 3 gates
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.

---

## Slice 4 — Scoped Host Image Proxy, Disk LRU Cache, Prefetch + Backfill, & Early WebView2 Spike

**Objective:** Build a per-producer-scoped, SSRF/DNS-pinned, header-sniffed disk LRU image cache and asynchronous Tauri `clipline-img` custom URI scheme protocol (`http://clipline-img.localhost/img?scope=<scope>&mode=<cache|fetch>&url=<encoded>`), hook prefetch onto all real save/enrichment/review/backfill paths with Rust-vs-JS URL parity tests, wire uninstall cleanup, and spike real Windows WebView2 CORS before Slice 5.

### Task 4.1: Scoped raster validation (PNG/JPEG/WebP), DNS-pinned fetch, & single-file disk LRU (`src/image_proxy.rs`)
- [ ] **Red (`src/image_proxy.rs`, `src/uninstall.rs`):** Add neutral/Windows unit tests covering:
  - **Per-producer scope authorization & URL normalization:**
    - Cache key is `sha256(scope + "\0" + normalized_url)` where `normalized_url` is parsed once via `reqwest::Url` + `parse_https_url_and_origin` (<= 2048 chars, `https://`, no userinfo, no control chars, no IP literals/localhost/IPv4-mapped IPv6).
    - Scope `"league_of_legends"` allows only `https://ddragon.leagueoflegends.com`; `"osu"` allows only `https://assets.ppy.sh`; any plugin scope `<producer_id>` checks that producer's live `PluginAssetPolicy` in `GameRegistry`. CS2 cannot read or fetch League/osu! URLs.
    - **Uninstalled-producer cache exception:** When `scan.rs` / `get_clip_markers` sanitizes `plugin_data` for a `producer_id` absent from `GameRegistry`, instead of unconditionally dropping `https://` `image_ref`s, it checks `ImageProxyCache::contains_cached(producer_id, normalized_url)`: cached entries retain their normalized `https://` reference (so the UI builds the proxy URL once — `resolveImageRef` rejects already-proxied input), while uncached entries degrade to `None` / glyph. On `clipline-img`, `mode=cache` serves valid scoped disk entries with zero outbound fetches, and `mode=fetch` denies unregistered/revoked producers with zero outbound fetches (including rejecting in-flight completion if revoked mid-fetch!).
    - Rejects any caller-supplied `clipline-img://` or `http://clipline-img.localhost` URL in untrusted manifest/sidecar fields.
  - **Tightened header-sniffed raster validation (zero full decode):**
    - Remote policy accepts PNG (`IHDR` >= 29 bytes + valid chunks), WebP (RIFF/chunk lengths + `VP8X` canvas consistency), and JPEG (`SOI`, fill bytes, lengthless markers, validated APP/COM/DQT/DHT skips, baseline/progressive `SOF0`/`SOF1`/`SOF2`, non-zero dimensions `1..=2048` x `1..=2048`), <= 2 MiB; rejects SVG, HTML, GIF, animated PNG/WebP, malformed JPEG segments, truncated PNG chunks, WebP canvas mismatches, dimension bombs (`65535x65535`), and oversized bodies.
  - **Hardened single-file disk LRU cache:**
    - Single committed file per entry (`<hash>.img`) written via atomic sibling temp write + rename, re-sniffed on read for integrity/MIME; leftover temp files cleaned on startup; no symlinks/reparse points followed inside cache dir.
    - In-memory LRU index (rebuilt from disk on startup, zero disk metadata writes on gallery scroll!), evicting oldest-accessed entries off the main thread when exceeding `MAX_IMAGE_CACHE_BYTES` (64 MiB) or `MAX_IMAGE_CACHE_ENTRIES` (2,000); recovers cleanly from corrupt files or eviction racing a read.
    - `uninstall.rs` + `windows/hooks.nsh` include `"image-cache"` alongside `"cloud-cache"`.
  - **Strict `mode=cache` vs `mode=fetch` + SSRF/DNS pinning + concurrency bounds:**
    - `mode=cache` performs zero network I/O and returns miss immediately even while a `mode=fetch` for the same key is in flight.
    - `mode=fetch` uses a dedicated unauthenticated client (`no_proxy()`, `Policy::none()`, no cookies/Referer, 10s total timeout, `Content-Length` precheck, `bounded_http::response_bytes_limited`) with public-IP + IPv4-mapped IPv6 + mixed-answer validation and DNS pinning (reusing `cloud_upload/direct.rs` helpers; mock-server override strictly `#[cfg(test)]`), single-flight dedupe, concurrency semaphore (4 active), bounded pending queue (64 distinct URLs), and short negative cache (60s for 404/invalid responses).
- [ ] **Green (`src/image_proxy.rs`, `src/cloud_upload/direct.rs` shared public-IP/DNS-pin helper, `src/uninstall.rs`, `windows/hooks.nsh`):** Implement `ImageProxyCache`, scoped authorization, strict PNG/JPEG/WebP header sniffer, single-file atomic LRU, DNS-pinned fetcher, and uninstall cleanup.

### Task 4.2: Asynchronous `clipline-img` Tauri URI scheme protocol & exact CORS/header contract
- [ ] **Red (`src/image_proxy.rs`, `tests/ui_contract.rs`):** Add tests verifying:
  - Request parser accepts `GET` only on `clipline-img://localhost/img?...` (Wry's reversed form of DOM `http://clipline-img.localhost/img?...`), validates exact authority (`localhost`), exact path (`/img`), bounded query length, no duplicate or unknown query params (`scope`, `mode`, `url` only), and single-pass decoding preserving inner URL query chars (`+`, `%`, `&`).
  - Response headers:
    - Success (`200`): exact `Content-Type` (`image/png`, `image/jpeg`, `image/webp`), `Cache-Control: private, max-age=86400`, `X-Content-Type-Options: nosniff`, and unconditional `Access-Control-Allow-Origin: http://tauri.localhost` (NO `Vary: Origin`, preventing cache splits between `<img>` and CSS `mask-image`).
    - Miss/Error (`400`/`403`/`404`): `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, `Access-Control-Allow-Origin: http://tauri.localhost`.
  - Contract test in `tests/ui_contract.rs` pins `useHttpsScheme` unset in `tauri.conf.json` so `http://tauri.localhost` remains exact, and adds `clipline-img: http://clipline-img.localhost` to `tauri.conf.json` `img-src` in Slice 4 (so Task 4.4's WebView2 spike actually exercises CORS instead of failing CSP; Slice 5 then removes the third-party CDN tokens).
  - `register_asynchronous_uri_scheme_protocol("clipline-img", ...)` spawns owned work off-thread and responds exactly once on every outcome.
- [ ] **Green (`src/image_proxy.rs`, `src/app/setup.rs`, `apps/clipline-app/tauri.conf.json`):** Register `clipline-img` protocol, add `clipline-img: http://clipline-img.localhost` to `img-src`, and manage `Arc<ImageProxyCache>` under `%LOCALAPPDATA%\Clipline\image-cache`.

### Task 4.3: Real prefetch hooks, Rust-vs-JS URL parity, & cold-cache library backfill
- [ ] **Red (`src/image_proxy.rs`, `src/library/scan.rs`, `src/library/export_trim.rs`, `tests/player_core.rs`):** Add tests verifying:
  - **Boa parity test:** Rust `collect_clip_remote_image_urls(...)` generates byte-identical scoped `(scope, url)` pairs as JS `player-core.js` for League (current manifest `data_dragon.version`, champion aliases such as `Wukong -> MonkeyKing`, participant portraits, summoner spells, items), osu! (explicit `cover_url` restricted to `https://assets.ppy.sh` vs generated beatmapset cover URL), and sanitized `plugin_data` v1 `remote_image_origins` URLs — capped per clip (max 32 URLs).
  - Prefetch hooks fire non-blocking on: (1) common clip post-save event (`src/app/events.rs:195`); (2) successful marker-inclusive trim export directly inside `src/library/export_trim.rs` (since trim export returns directly from its Tauri command without emitting recorder `Event::Saved`, keeping durable `asset:`/`https://` refs in the exported sidecar); (3) successful osu! enrichment (`src/osu_enrichment.rs:380`, fired **after** `gc::lock_clip_mutations()` drops at `:373`); (4) local clip Review open (for League, osu!, AND plugin clips — not only `get_clip_markers`!); and (5) bounded, deduped, low-priority background gallery backfill after library scan (emitting a debounced `image-cache-updated` event when newly cached artwork arrives so upgraded libraries or Data Dragon version bumps refresh cards cleanly without staying stuck on initials).
- [ ] **Green (`src/image_proxy.rs`, `src/app/events.rs`, `src/library/export_trim.rs`, `src/osu_enrichment.rs`, `src/library/scan.rs`, `src/app/commands.rs`):** Wire all five prefetch/backfill hooks and `image-cache-updated` event.

### Task 4.4: Slice 4 gates & early Windows WebView2 protocol spike
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.
- [ ] **Early WebView2 spike (Windows):** Launch `clipline-app` via a Paseo terminal and verify in DevTools that a `http://clipline-img.localhost/img?scope=...&mode=fetch&url=...` request resolves cleanly for both `<img>` and CSS `mask-image` with zero CORS errors before proceeding to Slice 5!

---

## Slice 5 — Frontend Proxy Wiring, CSS-Mask Fallback, Exact CSP Tokens, & Final WebView2 Verification

**Objective:** Thread scoped `proxyUrl` through every `player-core.js` and DOM sink (closing the `galleryCardIcon` and osu! `cover_url` bypasses), add off-DOM `Image()` error fallback for proxied CSS masks so failed icons never render blank pins, lock `tauri.conf.json` `img-src` to exact zero-third-party tokens, verify every M4 verification-matrix item on real Windows WebView2, and update `handoff.md`.

### Task 5.1: Scoped `proxyUrl` propagation, CSS-mask fallback, & exact `img-src` CSP
- [ ] **Red (`tests/player_core.rs`, `tests/ui_contract.rs`):**
  - **CSP contract (`tests/ui_contract.rs:1167`):** Assert exact allowed `img-src` directive tokens (`'self'`, `asset:`, `http://asset.localhost`, `clipline-img:`, `http://clipline-img.localhost`, `data:` — no `blob:`, zero third-party origins with `https://assets.ppy.sh` and `https://ddragon.leagueoflegends.com` removed) and no `style-src` / `connect-src` widening.
  - **Boa `player-core.js` tests (`tests/player_core.rs`):**
    - Standardize proxy URL format to `http://clipline-img.localhost/img?scope=<scope>&mode=<cache|fetch>&url=<encoded>` (migrating the legacy `/?u=` test at `tests/player_core.rs:6493`).
    - `PlayerCore.imageProxyUrl(url, mode, scope)` validates `https://` input (rejecting `http://`, `clipline-img://`, `http://clipline-img.localhost`, `javascript:`, etc.) and encodes `scope`, `mode`, and `url`.
    - `PlayerCore.resolveImageRef(raw, { sink: "mask", proxyUrl })` accepts remote `https://` ONLY when `proxyUrl` is provided and returns a host-owned `http://clipline-img.localhost/img?...` URL; still rejects raw `https://` without `proxyUrl` and raw `http://clipline-img.localhost` input!
    - Verify `options.proxyUrl` propagates through ALL paths: `resolveGalleryCard`, `pluginSummaryCardPreview(clip, options)` (`:1505`), `galleryCardIcon` `type: "asset"` `src`/`url` (`:1378`, closing bypass), osu! explicit `cover_url` (`:699`, enforcing `https://assets.ppy.sh` + proxy), `pluginReviewMarkers(..., options)` (`:1757`), `pluginReviewIntervals(..., options)` (`:1824`), `resolveMetadataGroups`, and `resolveReviewRail`.
    - Gallery surfaces pass `mode: "cache"`; Review surfaces pass `mode: "fetch"` when `producer_id` is present in the installed plugin catalog (or a native provider) and `mode: "cache"` when `producer_id` is absent from the installed catalog (never relying on `plugin_presentation === null`, since an installed plugin may omit `presentation`). Existing tests omitting `proxyUrl` stay backwards-compatible.
  - **DOM sink & fallback tests (`tests/ui_contract.rs`):**
    - Migrate `tests/ui_contract.rs:8329` to verify proxied remote marker icons render as CSS `mask-image` backed by an off-DOM `Image()` (`crossOrigin = "anonymous"`) probe that falls back to the text glyph on `onerror` (preventing silent blank pins!).
    - Verify final DOM sinks for plugin card, marker mask, interval, metadata portrait/strip, manifest-provided icon, and `image-cache-updated` gallery card refresh.
    - Verify offline interval-only review **and search** (`verification matrix:340`) and a fresh Review open after uninstall with an empty browser cache, a warm scoped disk cache entry, and zero outbound requests (cached local renders; uncached degrades to glyph).
    - Confirm retained guarantees: per-producer CDN denial, declarative Setup workflow, uncatalogued settings round-trip, and `m3_dead_branch_architecture_guard`.
- [ ] **Green (`apps/clipline-app/tauri.conf.json`, `ui/player-core.js`, `ui/library-cards.js`, `ui/library-rails.js`, `ui/review-timeline.js`, `ui/review-player.js`, `ui/main.js`):** Remove third-party CSP `img-src` entries (leaving exact host tokens), implement `PlayerCore.imageProxyUrl`, propagate scoped `proxyUrl` through every surface (using `mode: "cache"` for gallery and uninstalled-producer Review), add `Image()` error fallback for CSS masks, and wire `image-cache-updated` refresh.

### Task 5.2: Real Windows WebView2 acceptance, final gates, & `handoff.md`
- [ ] Run `$env:CI = "1"; cargo test --workspace` (100% green).
- [ ] Run fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings` (zero warnings).
- [ ] Build `clipline-plugin-host` + `clipline-app` and launch via a **Paseo terminal** for real Windows WebView2 acceptance:
  - **Zero third-party CSP + offline local artwork:** DevTools console/network show zero CSP violations and zero direct requests to `ddragon.leagueoflegends.com` or `assets.ppy.sh`; League gallery portraits & osu! play-rail covers load via `http://clipline-img.localhost`; cached gallery cards load completely offline with zero network requests on scroll; cold-cache backfill populates upgraded libraries; uncached cards show initials/glyphs cleanly.
  - **WebView2 CSS-mask CORS & fallback:** Proxied remote marker icon renders visibly inside timeline CSS `mask-image` via `http://clipline-img.localhost` with zero CORS errors, and a 404/denied icon falls back visibly to its glyph (never a blank pin).
  - **Developer Mode live CS2 override:** Enable Developer Mode in Settings -> Games, enable **"Override bundled CS2 tracker"** (so a candidate claiming `cs2.exe` is permitted), select a local CS2 plugin folder (distinct `producer_id`, `game_key: "cs2"`), approve initial permissions, explicitly enable the default-disabled local tracker in Supported Games, verify permanent **"Unreviewed local plugin"** badge and host-injected CS2 Setup tab (`cs2_gsi`), send a live CS2 GSI POST through replay save, verify custom marker + snapshotted `asset:` icon renders, verify `..`/junction `asset:` sidecar ref degrades to glyph, edit manifest to grow permissions and click **Reload** -> verify permission-growth pause -> **Approve & activate** (and **Dismiss** restoring bundled CS2), verify worker `console.*` logs appear in the log viewer and Clear cleanly.
  - **CLI runner volunteer smoke test:** Run `cargo run -p clipline-plugin-runtime --bin clipline-plugin-test -- <volunteer-quickstart-dir> <capture.jsonl> --respawn-every 5` and against bundled CS2 (`--bundled`).
- [ ] Update `handoff.md` with M4 completion summary and open/merge final M4 PR into `develop`.
