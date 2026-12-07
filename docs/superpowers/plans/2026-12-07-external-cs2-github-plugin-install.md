# External CS2 Plugin Extraction & Developer Mode GitHub Installer Plan

**Goal:** Permanently remove the bundled CS2 plugin from `clipline`, publish it in its own standalone repository (`C:\Users\dain\Projects\clipline-plugin-cs2` → public `https://github.com/Clipline-CC/clipline-plugin-cs2`), and add multi-plugin **Install from GitHub** (plus **Check update** and **Remove**) inside **Settings → Games → Developer Mode** so a user can paste `https://github.com/<owner>/<repo>` into Settings with explicit permission approval, full worker sandboxing, content-hash integrity checks, and clean multi-plugin lifecycle management.

> **Release hold:** Do **not** cut a Nightly or Stable release between Slice 1 and Slice 3, or `develop` would ship with no CS2 install path. (Carry-forward reminder: publish M1 in Stable before cutting any release containing M2/M3/M4.)

## Architecture & Security Invariants (incorporating Fable 5.2 review)

1. **Host/plugin boundary preserved:** `cs2_gsi.rs` (loopback HTTP listener), `cs2_config.rs` (Steam `.cfg` installer), `cs2_setup.rs`, and a **host-owned** `host_cs2_gsi_setup_tab()` definition (moved out of the bundled CS2 manifest into host code in `game_plugins.rs`) stay in `clipline-app`. Only the pure JS plugin (`clipline-plugin.json`, `transform.js`, `assets/icon.png`) moves to `Clipline-CC/clipline-plugin-cs2`.
2. **Plugin identity (`clipline_cs2` + `game_key: "cs2"` + Windows device-name rejection):**
   - Keep `RESERVED_BUILT_IN_IDS` (`league_of_legends`, `valorant`, `cs2`, `osu`) intact; name the external CS2 plugin **`clipline_cs2`** (avoiding collision with the `cs2_gsi` telemetry source, tab ID, and `games.cs2_gsi` settings key) with `game_key: "cs2"`.
   - Reject Windows reserved device names (`con`, `prn`, `aux`, `nul`, `com1`..`com9`, `lpt1`..`lpt9`) in neutral `clipline_plugin_protocol::ids::validate_plugin_id` so plugin IDs are always safe directory and icon-cache filenames.
3. **Source-bound identity & clean settings lifecycle:**
   - Every `InstalledGithubPluginRecord` stores GitHub's immutable numeric `repo_id: u64`, canonical `full_name: String` (`owner/repo`), `installed_ref: String` (tag or default branch), `is_release_tag: bool`, pinned 40-hex `commit_sha: String`, `version: String`, `version_dir: String` (`<sha12>`), persisted `content_sha256: String`, and `approved_permissions: PluginPermissionSnapshot`.
   - `PluginPermissionSnapshot` keys identity on a typed `PluginSourceIdentity` (`LocalFolder { canonical_folder_path }` vs `GithubRepo { repo_id, full_name }`), never comparing staging/version directory paths for GitHub plugins.
   - Reject any fresh install whose `producer_id` is already owned by a different `repo_id`, and reject any update whose manifest `producer_id` or GitHub `repo_id` changed (catching renamed or re-registered repos).
   - Fresh GitHub installs ALWAYS force `games.plugins.<producer_id>.enabled = false` (default-disabled), and **Remove** deletes `games.plugins.<producer_id>` so a later plugin reusing that ID cannot silently inherit `enabled: true` or stale config.
4. **In-memory staging, allowlist extraction, & single-commit versioned storage:**
   - Download the zipball into memory (10 MiB hard cap via `bounded_http::response_bytes_limited`).
   - Open the zip in memory with `zip` 9 and **extract strictly by manifest allowlist**: strip the single top-level GitHub wrapper directory, locate `clipline-plugin.json`, validate the manifest, then read ONLY `clipline-plugin.json`, the manifest `entry`, and declared `assets/*` entries (rejecting duplicate archive names, symlink mode `0o120000`, and oversize files via counted reads rather than trusting archive headers; use a generous central-directory entry cap so real repos with `fixtures/`, `README.md`, and `.github/` are never rejected). Archive entry names never become raw filesystem paths.
   - Compute deterministic `content_sha256` over the canonical manifest + entry + sorted asset bytes, and hold the validated immutable snapshot **in memory** as the pending candidate (no `.staging/` folder on disk, zero stage→approve TOCTOU).
   - On **Approve**, write the allowlisted files into a content-addressed version directory `%APPDATA%\Clipline\plugins\<producer_id>\<sha12>\`, read back via handle-anchored `load_local_plugin_folder`, verify `content_sha256` matches, then persist `settings.json` pointing to `<sha12>` (**the single commit point**). Delete superseded version directories best-effort after commit and sweep unreferenced version directories at startup. Re-verify `content_sha256` on startup hydration to detect on-disk tampering.
5. **Hardened GitHub network resolution & async single-flight:**
   - Strict repo URL parser accepting `https://github.com/<owner>/<repo>` (optional trailing `/` or `.git`) or `owner/repo` shorthand; rejects non-HTTPS, non-`github.com`, userinfo `@`, query/fragment, traversal, or extra path segments.
   - `/releases/latest` does not return a commit SHA: resolve `tag_name` through `/repos/{owner}/{repo}/commits/{percent_encoded_tag}` (or fall back on 404 to `/repos/{owner}/{repo}` `default_branch` → `/commits/{percent_encoded_branch}`) to obtain a pinned 40-hex SHA, and download the zipball strictly by that 40-hex SHA (`https://codeload.github.com/{owner}/{repo}/zip/{sha}`) so a moved tag cannot change what was reviewed.
   - Manual redirect handling on a `Policy::none()` + `no_proxy()` client (matching `bounded_http`), allowlisting ONLY `api.github.com` and `codeload.github.com` (max 3 hops), sending a generic `User-Agent: Clipline`, with test endpoint overrides strictly `#[cfg(test)]`-only (unreachable from commands, settings, or env).
   - Typed error variants for clean UX: 404 (missing or private repo), 403/429 (rate-limited with reset timestamp), 409 (empty repo), oversize archive/file, missing root `clipline-plugin.json`, and Git LFS pointer icon detection.
   - `stage_github_plugin` and `check_update_github_plugin` are `async`, single-flight, hold **no lock across `.await`**, and re-check under the lock that Developer Mode is still enabled before storing a pending candidate.
   - **Check update** never auto-activates: it always shows `from_sha → to_sha` (and permission diff if any) and requires an explicit user click to apply, avoiding surprise drops of an active replay buffer.
6. **Per-plugin multi-plugin state model & precedence:**
   - Replace the single global `DevPluginLifecycle` enum with per-plugin state (`local_folder` state + `BTreeMap<String, GithubPluginEntryState>` + per-plugin pending approvals), so `settings.json` backup recovery can hold N simultaneous pending approvals cleanly without dropping any.
   - Resolve duplicate executable claims per plugin **before** calling `GameRegistry::build` so one broken or conflicting plugin never takes down other installed plugins at startup.
   - **Precedence rule:** An active local-folder Dev Mode plugin shadows an installed GitHub plugin with the same `producer_id` or `executable_names` (preserving the clone → edit → load-folder authoring loop after `override_bundled_cs2` is deleted).
   - Parse `DeveloperPluginSettings.installed` leniently per record so one corrupt entry never wipes all of `dev_plugin`.
   - Delete `override_bundled_cs2` outright (bundled CS2 never shipped in any release tag; serde ignores stale keys on dev machines).
7. **Platform discipline & quality gates:** Neutral crates stay platform-neutral and green on Ubuntu + Windows CI; all `unsafe` stays inside `windows/`; `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clean -p <crate>; cargo clippy --workspace --all-targets -- -D warnings` pass before every PR; never run `cargo fmt -p clipline-app`.

---

## Step 0 — Extract & Publish `Clipline-CC/clipline-plugin-cs2`

- [ ] Create local git repo `C:\Users\dain\Projects\clipline-plugin-cs2` containing:
  - `clipline-plugin.json` (`id: "clipline_cs2"`, `version: "1.0.0"`, `game_key: "cs2"`, `game_name: "Counter-Strike 2"`, `telemetry_source: "cs2_gsi"`, `recording_mode: "replays_only"`, `default_enabled: false`, `executable_names: ["cs2.exe"]`, `entry: "transform.js"`, `assets: { icon: "assets/icon.png" }`, unprivileged `presentation` with `event_rail`, `search_facets` (`map`), and `general` settings tab — relying on Clipline's host-injected CS2 `Setup` tab).
  - `transform.js` and `assets/icon.png` copied from `apps/clipline-app/plugin-seeds/cs2/`.
  - All 6 CS2 `.jsonl` fixtures from `crates/clipline-plugin-runtime/tests/fixtures/cs2/` plus generated `--golden` expected outputs and a GitHub Actions CI workflow running `clipline-plugin-test`.
  - `README.md`, `LICENSE-MIT`, `LICENSE-APACHE`.
- [ ] Verify the standalone repo passes `cargo run -p clipline-plugin-runtime --bin clipline-plugin-test -- C:\Users\dain\Projects\clipline-plugin-cs2 C:\Users\dain\Projects\clipline-plugin-cs2\fixtures\casual-round.jsonl --respawn-every 5` (without `--bundled`).
- [ ] Create public GitHub repo `Clipline-CC/clipline-plugin-cs2`, push `main`, tag `v1.0.0`, and publish GitHub Release `v1.0.0`.

---

## Slice 1 — Remove Bundled CS2, Host-Own Setup Tab, Reject Device-Name IDs, & Enable Multi-Worker Registry

**Objective:** Permanently delete `apps/clipline-app/plugin-seeds/cs2/` from `clipline`, move `host_cs2_gsi_setup_tab()` into host code, reject Windows device names in `validate_plugin_id`, delete `override_bundled_cs2`, generalize `GameRegistry` to load multiple external worker plugins with per-plugin conflict filtering and local-folder shadowing, record the Dev-Mode-only GitHub install addendum in the design spec, and keep real transform coverage via a frozen test-only fixture.

### Task 1.1: Protocol hardening & spec addendum
- [ ] **Red (`crates/clipline-plugin-protocol/src/ids.rs`):** Add unit tests asserting `validate_plugin_id` rejects Windows reserved device names (`con`, `prn`, `aux`, `nul`, `com1`..`com9`, `lpt1`..`lpt9`).
- [ ] **Green (`crates/clipline-plugin-protocol/src/ids.rs`, `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md`):**
  - Reject reserved Windows device names in `validate_plugin_id`.
  - Add a short addendum to `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` recording the Developer-Mode-only GitHub install path and noting that isolation rests on Boa having no I/O (not AppContainer).

### Task 1.2: Remove bundled CS2, host-own CS2 Setup tab, & multi-worker registry
- [ ] **Red (`game_plugins/tests.rs`, `games.rs`, `dev_plugins.rs`, `app/dev_plugins_cmd.rs`):** Add/update tests verifying:
  - `GameRegistry::default_registry()` contains only native profiles (`league_of_legends`, `osu`) and zero bundled JS worker plugins.
  - `host_cs2_gsi_setup_tab()` builds the CS2 `Setup` tab directly in host code with no dependency on a bundled manifest, and any approved `cs2_gsi` plugin claiming `cs2.exe` registers cleanly without `override_bundled_cs2`, gets host-injected CS2 `Setup` + `cs2_gsi_prompt_on_enable` + `cs2_gsi_status`, and clamps to `replays_only`.
  - `GameRegistry::build_with_workers` accepts multiple worker plugins; per-plugin pre-filtering resolves duplicate executable claims cleanly (keeping earlier/higher-precedence plugins active and reporting a per-plugin conflict error rather than failing the whole registry), with local-folder plugins shadowing installed GitHub plugins on `producer_id` or `executable_names`.
- [ ] **Green:**
  - Delete `apps/clipline-app/plugin-seeds/cs2/`.
  - Remove `bundled_cs2_worker_plugin()` from `apps/clipline-app/src/game_plugins.rs`; make `host_cs2_gsi_setup_tab()` host-owned; replace `build_with_dev_override` with `GameRegistry::build_with_workers`.
  - Delete `override_bundled_cs2` from `DeveloperPluginSettings`, `dev_plugins.rs`, `dev_plugins_cmd.rs`, `app/setup.rs`, `ui/index.html`, and `ui/settings-dev-plugins.js`.
  - Keep a frozen test-only v1.0.0 CS2 fixture under `crates/clipline-plugin-runtime/tests/fixtures/` (test-only, never bundled in `clipline-app`) so `cs2_fixtures.rs`, `cli_runner.rs`, `supervisor_integration.rs`, `m2_benchmarks.rs`, `sdk_contract.rs`, and `ui_contract.rs` retain full regression coverage against a real transform while shipping zero CS2 plugin code inside `clipline-app`.
- [ ] **Verify & PR:** Run `$env:CI = "1"; cargo test --workspace` + fresh-cache Clippy, push PR into `develop`, confirm Ubuntu + Windows CI + Devin Review green, squash-merge.

---

## Slice 2 — Hardened GitHub Plugin Fetcher, Allowlist Zip Extractor, & Per-Plugin Multi-Plugin State

**Objective:** Build the backend engine for resolving, downloading, allowlist-extracting, content-hashing, persisting, hydrating, and removing multiple GitHub-sourced plugins under `%APPDATA%\Clipline\plugins\<producer_id>\<sha12>\`, with strict GitHub host allowlisting, per-plugin state, lenient settings parsing, and full `httpmock` coverage.

### Task 2.1: GitHub URL parser, SHA-pinned resolver, & in-memory allowlist Zip extractor (`apps/clipline-app/src/github_plugins.rs`)
- [ ] **Red (`src/github_plugins.rs`):** Add unit & `httpmock` tests covering:
  - URL parser: accepts `https://github.com/owner/repo` (optional `/` or `.git`) and `owner/repo` shorthand; rejects non-HTTPS, non-`github.com` hosts, userinfo `@`, query/fragment, extra path segments, traversal `..`, invalid owner/repo chars.
  - Release & default-branch resolution: `/releases/latest` resolves `tag_name` via `/repos/{owner}/{repo}/commits/{percent_encoded_tag}` to a pinned 40-hex SHA and fetches `codeload.github.com/{owner}/{repo}/zip/{sha}`; 404 on `/releases/latest` falls back to `/repos/{owner}/{repo}` (`id`, `full_name`, `default_branch`) → `/commits/{percent_encoded_branch}` → zipball by 40-hex SHA.
  - Manual redirect & bounds: uses `Policy::none()` + `no_proxy()` + generic `User-Agent: Clipline`; follows at most 3 redirects strictly within `api.github.com` and `codeload.github.com`; rejects redirects to non-GitHub hosts; enforces 10 MiB download cap via `bounded_http::response_bytes_limited`; endpoint base URLs are `#[cfg(test)]`-only.
  - Typed error cases: 404 (missing/private), 403/429 (rate-limited with reset timestamp), 409 (empty repo), oversize archive/file, missing root `clipline-plugin.json`, and Git LFS pointer file in `assets/*`.
  - In-memory allowlist zip extractor (`zip` 9): strips single wrapper dir; reads ONLY `clipline-plugin.json`, manifest `entry`, and declared `assets/*`; allows repos with >64 non-plugin files (`README.md`, `fixtures/`, `.github/`); rejects duplicate names, symlink mode (`0o120000`), counted-read oversize files, zip-slip/traversal, and invalid PNG/WebP assets; computes deterministic `content_sha256` and returns an immutable in-memory staged package.
- [ ] **Green (`apps/clipline-app/src/github_plugins.rs`):** Implement `parse_github_repo_url`, `GithubPluginError`, `StagedGithubPluginPackage`, `resolve_and_stage_github_plugin`, `extract_plugin_from_zip_bytes`, `write_versioned_plugin_dir_and_verify`, and `sweep_unreferenced_plugin_versions`.

### Task 2.2: Per-plugin persistence, `PluginSourceIdentity`, tamper detection, & uninstall test
- [ ] **Red (`src/settings/games.rs`, `src/dev_plugins.rs`, `src/uninstall.rs`):** Add tests verifying:
  - `DeveloperPluginSettings.installed` parses leniently per record (one malformed record is dropped without resetting other installed plugins or `dev_plugin.enabled`) and enforces `MAX_INSTALLED_GITHUB_PLUGINS = 16`.
  - `PluginPermissionSnapshot` uses `PluginSourceIdentity` (`LocalFolder` vs `GithubRepo { repo_id, full_name }`), so staging in memory and committing to `plugins/<producer_id>/<sha12>/` never triggers spurious path-change re-prompts on restart.
  - Repo-ID ownership binding: rejects installing repo B with a `producer_id` owned by repo A; rejects updating if `producer_id` or `repo_id` changed.
  - Multi-plugin `DevPluginManager`: tracks per-plugin state and N simultaneous pending approvals (e.g., after `settings.json` backup recovery); verifies `content_sha256` on startup hydration and marks tampered/corrupt installs as failed without crashing other plugins; sweeps unreferenced `<sha12>` version directories on startup; enforces local-folder precedence over installed GitHub plugins; unloads all plugins when Developer Mode is toggled off while retaining `installed` records for re-enabling.
  - Uninstall regression test confirming `uninstall.rs` removes `%APPDATA%\Clipline\plugins` as part of `%APPDATA%\Clipline`.
- [ ] **Green (`src/settings/games.rs`, `src/dev_plugins.rs`, `src/uninstall.rs`):** Implement `InstalledGithubPluginRecord`, `PluginSourceIdentity`, per-plugin `DevPluginManager` state + single-flight async fetch guard, versioned write/verify/sweep, and uninstall test.
- [ ] **Verify & PR:** Run `$env:CI = "1"; cargo test --workspace` + fresh-cache Clippy, push PR into `develop`, confirm Ubuntu + Windows CI + Devin Review green, squash-merge.

---

## Slice 3 — Transactional Tauri Commands, Developer Mode GitHub UI, & Live End-to-End Verification

**Objective:** Expose async/transactional Tauri commands routed through a testable `run_dev_plugin_transaction` helper, build the **Install from GitHub** + per-plugin **Check update** / **Remove** UI inside **Settings → Games → Developer Mode**, cover with Boa DOM contract tests, and verify live by pasting `https://github.com/Clipline-CC/clipline-plugin-cs2` directly into Clipline Settings.

### Task 3.1: Async staging & transactional Tauri commands (`apps/clipline-app/src/app/dev_plugins_cmd.rs`, `src/app/setup.rs`)
- [ ] **Red (`src/app/dev_plugins_cmd.rs`):** Route tests through the real `run_dev_plugin_transaction` (removing the duplicate `#[cfg(test)]` twin) and verify:
  - `stage_github_plugin(url)` is `async`, single-flight, holds no lock across `.await`, re-checks Developer Mode is still enabled before storing the pending candidate, returns `candidate_id` + repo/ref/SHA/version + `PluginPermissionSnapshot` + `PluginPermissionDiff` without mutating active plugins or restarting capture.
  - `check_update_github_plugin(producer_id)` is `async`, single-flight, holds no lock across `.await`, reports up-to-date when `commit_sha` matches, and stages a pending update candidate (`from_sha → to_sha` + permission diff) without auto-activating or dropping a live replay buffer.
  - `approve_github_plugin(candidate_id)` writes `plugins/<producer_id>/<sha12>/`, reads back via `load_local_plugin_folder`, verifies `content_sha256`, forces `games.plugins.<producer_id>.enabled = false` on fresh install, validates `GameRegistry` before detaching GSI, commits `settings.json` (single commit point; cleans up the new `<sha12>` dir on failure without touching prior active version), best-effort deletes old `<sha12>` dirs, syncs `Cs2GsiHost`, and emits `game-plugins-changed` + `dev-plugin-state-changed`.
  - `dismiss_github_plugin_approval(candidate_id)` drops the in-memory candidate without restarting capture.
  - `remove_github_plugin(producer_id)` removes the record and deletes `games.plugins.<producer_id>`, rebuilds `GameRegistry`, detaches GSI if no enabled `cs2_gsi` plugin remains, saves `settings.json`, deletes `plugins/<producer_id>` best-effort, and emits refresh events.
- [ ] **Green:** Implement and register all 5 commands in `src/app/dev_plugins_cmd.rs` and `src/app/setup.rs`.

### Task 3.2: Developer Mode Settings UI & Boa DOM tests
- [ ] **Red (`apps/clipline-app/tests/ui_contract.rs`):** Update/add Boa DOM behavioral tests covering:
  - **Install from GitHub** URL input + **Install** button + inline loading/typed-error display inside Developer Mode.
  - Permission review panel displaying `owner/repo`, release tag vs unreleased branch commit (`from_sha → to_sha` on update), plugin version, `producer_id`, executables, telemetry source, remote image origins, **Approve & install** / **Apply update** (sending exact `candidateId`), and **Cancel**.
  - Per-plugin installed GitHub list showing name, `producer_id`, `owner/repo @ ref (sha7)`, permanent `"Unreviewed"` badge, shadowed/tampered/error notices, **Check update**, and **Remove** buttons (plus handling N simultaneous pending approvals after backup recovery).
  - Removal of the obsolete **Override bundled CS2 tracker** checkbox from `index.html` and `settings-dev-plugins.js`.
- [ ] **Green (`apps/clipline-app/ui/index.html`, `ui/settings-dev-plugins.js`, `ui/styles.css`):** Wire UI controls cleanly alongside the existing local-folder Developer Mode picker and worker log viewer.

### Task 3.3: Final gates, live GitHub install test, & `handoff.md`
- [ ] Run `$env:CI = "1"; cargo test --workspace` and fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.
- [ ] Build `clipline-plugin-host` + launch `clipline-app` via a Paseo terminal, enable Developer Mode, paste `https://github.com/Clipline-CC/clipline-plugin-cs2`, inspect & approve permissions, enable Counter-Strike 2 in Supported Games, verify host-injected CS2 **Setup** tab, and test **Check update** and **Remove**.
- [ ] Update `handoff.md` and merge final PR into `develop`.
