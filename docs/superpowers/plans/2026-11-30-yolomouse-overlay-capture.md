# YoloMouse Cursor-Overlay Capture (#326)

> **For agentic workers:** Execute one slice per branch/PR into `develop`, strictly test-first
> (failing test -> minimal clean implementation -> workspace tests + fresh-cache Clippy + manual
> verification). Checkboxes stay unticked by repository convention. Do **not** bundle slices.

**Goal:** When the user opts in, Clipline recordings include what YoloMouse draws in its
separate overlay window (trails, 3D cursors, Vanguard "Passive" cursors), composited onto the
recorded game. Nothing else from the desktop is recorded.

**Base commit:** `develop` @ `848cc7a8` (`Merge pull request #328 …nightly-1.0.14-publication`).

**Issue:** #326. Users see the YoloMouse cursor but not its trail; under Vanguard Passive mode the
whole cursor is missing.

---

## Background & Evidence

### Root cause

Since 1.26, YoloMouse draws effects in a separate topmost click-through window. On Windows 11,
`CapturePlan::Wgc` (`apps/clipline-app/src/capture_policy.rs:26-40`) records the game with
`WgcCapture::for_window_client_on` (`service/capture.rs:560,565`). `CreateForWindow` captures
only the game's own surface plus the OS cursor, so the overlay is never recorded.

### Rejected alternatives

- **YoloMouse `Passive → DIRECT + Always`.** Rejected by Dain: the pointer flickers between the
  YoloMouse cursor and the League cursor.
- **WGC monitor capture with the Windows 10 cover guard.** Exempting click-through windows also
  records Discord's out-of-process overlay (DM previews). It also records Windows shell surfaces
  and DWM close/minimize animations (about 150–250 ms after `IsWindowVisible` flips). It copies
  the full monitor on every game present, and it does not help windowed games. Opus and Sol
  (GPT-6.2) each rejected it independently.
- **`IncludeSecondaryWindows`.** Measured: the overlay has no `GW_OWNER`, so this does not apply.
- **DXGI Duplication plus pointer compositing.** Fixes the hardware cursor, not the overlay
  window, and has the same whole-desktop privacy problem.

### Live probe (2026-11-30, YoloMouse via Steam, League Practice Tool, windowed 1920×1200)

The probe is the throwaway example `crates/clipline-capture/examples/overlay_probe.rs`. It is not
committed; recreate it from the PR description if needed.

| Fact | Value |
|---|---|
| Window | class `YoloMouseClass`, title `YoloMouseOverlay`, process `YoloMouse.exe` (runs elevated, so its image path may be unreadable) |
| Ex-style | `TOPMOST\|TRANSPARENT\|LAYERED\|TOOLWINDOW\|NOACTIVATE\|NOREDIRECTIONBITMAP` (DirectComposition) |
| Owner / affinity | none / `WDA_NONE` |
| Bounds | the whole monitor (5116×1436 on a 5120×1440 display, inset 2 px), **not** the game rect |
| WGC alpha | Real **premultiplied** alpha: 242k partial-alpha pixels with 0 premultiply violations; every α=0 pixel has RGB=0. Visual check over magenta is clean (glows, sparkles, no fringe). |
| Frame rate | About 59 fps while the trail animates. WGC delivers frames only on change. |
| Install marker | YoloMouse is Steam app **1283970** (`steamapps\appmanifest_1283970.acf`, `installdir "YoloMouse"`). |

### Product decisions (Dain, 2026-11-30)

- **YoloMouse-wide, not League-only.** The overlay follows whatever game is focused, so missing
  trails affect every game recorded through per-window WGC. Only the *whole-cursor* loss is
  Vanguard-specific: League/VALORANT force Passive mode.
- The setting is **OFF by default**.
- **One-time prompt when YoloMouse is installed.** On the first launch of the release that ships
  this, or any later launch once YoloMouse appears, Clipline asks once.
  **Yes:** turn the setting on. **No:** keep it off. **Either answer:** never show the prompt
  again.
- The setting, when on, composites the overlay onto whichever game is being recorded.

---

## Design

```
game WgcCapture (client crop, cursor on) ──┐
                                           ├─► OverlayCompositedCapture ─► CadencedCapture ─► encoder
overlay WgcCapture (held frame, cursor off)─┘      copy game → pooled out; draw overlay (premultiplied over)
```

- **Second session, allowlisted.** Open it only on a window that matches `OverlayIdentity`
  (YoloMouse). `SetIsCursorCaptureEnabled(false)` so the cursor is not drawn twice.
- **Hold the overlay frame; don't copy it.** The overlay spans the whole monitor (29 MB per
  frame on a 5120×1440 display). Keep the latest `Direct3D11CaptureFrame` alive, closing the
  previous one when a newer frame arrives, and sample the blend straight from its surface. The
  pool is created on the shared device, so no copy is needed. Use a 3-buffer pool so DWM always
  has a free buffer while one is held. The blend then reads the current client region on each
  draw. A cropped copy would go stale if the game moves while the overlay is unchanged, because
  WGC sends no new overlay frame then (Devin review on #329).
- **Compose into a separate pooled output texture, not in place.** `CadencedCapture` re-emits the
  last texture on idle (`service/capture.rs:134-161`), so in-place blending would double-blend.
  A separate output also lets an overlay-only change produce a new frame while the game is idle.
- **No time-based expiry.** WGC only delivers changed frames, so an idle cursor's last overlay
  frame stays valid. Detach on the item's `Closed` event, or when the window is hidden, cloaked
  or minimized, or no longer matches the identity.
- **Detach emits a clean frame.** Detaching immediately emits the last *pristine* game frame,
  with no overlay, so `CadencedCapture`'s idle repeat (`service/capture.rs:129-161`) does not
  keep re-sending a composite with the stale overlay. The same applies to any change to the
  composite's inputs (attach, detach, or a region change with an idle game): emit a fresh
  composite.
- **Blend:** `dst = src.rgb + dst.rgb·(1−src.a)` (`ONE, INV_SRC_ALPHA`). The output alpha is
  irrelevant because the encoder ignores it.
- **Shaders:** one fullscreen-triangle vertex shader and one sampling pixel shader, compiled once
  per device with `D3DCompile` (d3dcompiler_47 ships with Windows 10+; add feature
  `Win32_Graphics_Direct3D_Fxc`). No checked-in bytecode, no new crates.
- **Texture pool hazard:** `BgraTexturePool` treats a texture as idle based on its COM refcount
  (`d3d11.rs:142-147`). Never cache a view on a pooled texture; create the RTV/SRV per draw and
  drop it.

### Expected cost

Estimated; confirm in Slice 6.

- **Setting off, or YoloMouse not running:** zero, apart from a cheap `FindWindowW` poll (about
  every 250 ms).
- **Overlay active:** no overlay copy (the WGC frame is held), one extra client-sized copy
  (game → output), and one quad draw per output frame. Under 1% game FPS; CPU under 0.5% of one
  core.
- **VRAM:** the overlay's 3-buffer WGC pool is monitor-sized: about 25 MB at 1920×1080, 44 MB
  at 2560×1440, and 88 MB at 5120×1440. On top of that come 2–3 client-sized output textures
  (about 30 MB at 1920×1200). A 2-buffer pool would save one monitor-sized buffer but risks
  dropped overlay frames while one is held; measure both in Slice 6.

---

## Slices

| Slice | Branch | Area | Depends on |
|---|---|---|---|
| 1 | `feat/overlay-policy` | Neutral identity, geometry and CPU reference blend | — |
| 2 | `feat/overlay-gpu-blend` | D3D11 premultiplied blend (WARP-tested) | 1 |
| 3 | `feat/overlay-composited-capture` | Two-session capture engine and lifecycle | 1, 2 |
| 4 | `feat/overlay-setting` | Setting, service wiring, Settings → Capture toggle | 3 |
| 5 | `feat/overlay-install-prompt` | YoloMouse install detection and one-time prompt | 4 |
| 6 | `docs/overlay-verification` | Measurements, ddoc/handoff updates | 5 |

### Slice 1 — Neutral overlay policy (`crates/clipline-capture/src/overlay_policy.rs`)

Compile it `cfg(any(windows, test))`, like `fallback_policy`. Reuse `ScreenRect`
(`fallback_policy.rs:12-33`).

- [ ] Failing tests, then implement `OverlayIdentity { class, title, exe_name, steam_app_id }`
      and `YOLOMOUSE_OVERLAY`, with the single check
      `accepts(&OverlayCandidate { class, title, exe_name: Option<&str>, click_through, shown })`.
      Class and title must match exactly, and the window must be click-through and shown. The
      exe name is compared case-insensitively **when known**, because an elevated YoloMouse may
      hide its path. Capture (Slice 3) and the prompt's running check (Slice 5) both use
      `accepts`; there is no second matcher.
- [ ] `overlay_region(overlay: ScreenRect, overlay_size, target: ScreenRect, target_size) ->
      Option<OverlayRegion { src_x, src_y, dst_x, dst_y, width, height }>`, clamped to frame
      sizes that lag a resize. Tests cover: full-monitor overlay over a windowed game; game and
      overlay on different monitors (`None`); a negative virtual-desktop origin; partial
      off-screen intersection; empty rects.
- [ ] `blend_premultiplied(dst: [u8;4], src: [u8;4]) -> [u8;4]`, the CPU reference for Slice 2.
      Tests: α=0 leaves dst unchanged, α=255 replaces it, and a mid-alpha glow rounds correctly.
- [ ] Move the `YoloMouseOverlay` literal used by `apps/clipline-app/src/games.rs:1093-1101`
      tests to `YOLOMOUSE_OVERLAY`, so detection and capture share one definition.

### Slice 2 — GPU blend (`crates/clipline-capture/src/windows/overlay_blend.rs`)

- [ ] WARP failing test (`d3d11::create_device_for_tests`, runs on CI): build a known 8×8 game
      texture and a premultiplied overlay patch, draw the patch at `dst_origin`, read back with
      `nv12::read_bgra`, and compare every pixel to `blend_premultiplied` within ±1.
- [ ] `OverlayBlender::new(&ID3D11Device)` compiles the shaders and creates the blend, sampler
      and rasterizer state once. `draw(&context, target, overlay, region)` creates per-call views
      and draws one triangle with a viewport and scissor set to the destination rect.
- [ ] Test that drawing leaves `BgraTexturePool` able to reuse the target (refcount baseline
      restored).
- [ ] All `unsafe` stays in this module, with `// SAFETY:` comments.

### Slice 3 — Composited capture (`crates/clipline-capture/src/windows/overlay_capture.rs`)

- [ ] `WgcCapture` additions, test-first where neutral:
  - an option to disable cursor capture;
  - a held-frame mode for the overlay session: a 3-buffer pool, and the latest
    `Direct3D11CaptureFrame` kept alive instead of copied into the texture pool;
  - expose the game window's screen-space client rect (today it is computed inside
    `window_client_crop_state`, `window.rs:151-172`, and discarded).
- [ ] `OverlayCompositedCapture` owns:
  - the game `WgcCapture`;
  - `Option<AttachedOverlay { capture, hwnd, latest: Option<held frame> }>`;
  - the last pristine game texture, used to recompose on overlay-only changes and on detach;
  - an `OverlayBlender` and an output `BgraTexturePool`.
- [ ] `next_frame_timeout`:
  - poll for the overlay (about every 250 ms; `FindWindowW("YoloMouseClass",
    "YoloMouseOverlay")`, then verify the identity, visibility and cloak state);
  - drain the latest overlay frame;
  - on a game frame or an overlay change, copy game → out, draw overlay → out, and emit.
  The cadence semantics stay with `CadencedCapture`.
- [ ] Lifecycle edge cases, each with a test via an injectable window-query trait:
  - the overlay appears mid-recording, closes, or is recreated with a new HWND;
  - after a close, the **next emitted frame** has no overlay, even while the game is idle;
  - the game moves or resizes while the overlay is unchanged (the region is recomputed
    from the held frame, with no stale crop);
  - the game moves to another monitor (`None`, so detach);
  - the overlay session fails to open (log once, record the game only, never fail the
    recording).
- [ ] Device test (self-skips under `CI`): create a test-owned layered window with known
      per-pixel alpha, inject an identity that matches it, and assert that composited pixels
      appear in the game frame.

### Slice 4 — Setting and wiring

- [ ] `AppSettings.record_cursor_overlays: bool`, default `false`:
  - serde default;
  - `load_from_object` line (`settings/persistence.rs:179` pattern);
  - `to_service_options`, then a `ServiceOptions` field, then `open_screen_capture`
    (`service.rs:419`).
- [ ] `LiveBackend::WgcWithOverlay` (or wrap inside `Wgc`), built in `open_wgc_first_frame`
      (`service/capture.rs:457-470`), only for window sources when the setting is on.
      `diagnostic_label` reports `"WGC + cursor overlay"`.
- [ ] Windows 10 `FullscreenFallback`: in Desktop Duplication mode the overlay is already in the
      recording (click-through is exempt, `fallback_policy.rs:84`). Wrap its window-capture phase
      (`fullscreen_fallback.rs:205`) the same way, so covered or windowed play on Windows 10 also
      gets trails.
- [ ] **Known limit, by design (Devin review on #329):** with the setting **off**, Windows 10
      fullscreen Desktop Duplication still records YoloMouse effects. That is today's behavior,
      because duplication records the screen as shown. Removing them would mean abandoning
      duplication whenever YoloMouse runs, which brings back the yellow WGC border on Windows 10.
      So the setting controls *adding* the overlay to window capture. The Settings hint says
      so, and `ddoc.md` documents it.
- [ ] Settings → Capture row in `ui/index.html` `#settings-panel-capture`: **"Record YoloMouse
      cursor effects"**, with the hint "Adds YoloMouse trails and overlay cursors to recordings.
      Records only YoloMouse's own window." Fill and read it in `ui/settings.js`; add JS
      defaults.
- [ ] `tests/ui_contract.rs` assertions modeled on `reopen_window_after_update…` (`:1575-1600`),
      plus `settings/tests.rs` coverage for the default-false and round-trip cases.

### Slice 5 — Install detection and one-time prompt

- [ ] Neutral, test-first `cursor_overlay_prompt.rs` with
      `should_offer(answered: bool, yolomouse_installed: bool) -> bool`. It returns true only
      when YoloMouse is installed and the prompt has not been answered. It deliberately ignores
      the setting: a user who turned it on by hand before the prompt appeared is still asked
      once, and their answer wins.
- [ ] YoloMouse detection, using two signals:
  - **Installed:** a targeted check for `steamapps\appmanifest_1283970.acf` in each Steam
    library, using `steam_install_roots` / `steam_libraries_from_root`
    (`game_discovery.rs:389-403`, `:690-704`). Do not wait for `SteamLaunchCatalog` refreshes:
    those only run for unmatched game windows (`games.rs:346-379`), so they would miss a
    mid-session install (Devin review on #329).
  - **Running:** on each 500 ms detector tick, until the prompt is answered, a dedicated
    `FindWindowW("YoloMouseClass", "YoloMouseOverlay")` check runs, verified with
    `YOLOMOUSE_OVERLAY.accepts`. It runs **independently of game detection**, because
    `detect_active_game` returns before enumerating windows when no game is enabled
    (`games.rs:85-87`; Devin review on #329). Seeing the window counts as installed.
  - Only the Steam build ships the overlay, so there is no non-Steam fallback.
- [ ] Backend-owned `cursor_overlay_prompt_answered: bool`, preserved by
      `preserve_backend_owned_settings_fields` (`app/runtime_types.rs:160-171`), with its test.
- [ ] Check the installed signal on startup after first-run setup and every 10 minutes, and the
      running signal on every detector tick, until answered. Emit
      `cursor-overlay-prompt` and bring the window forward, following the Steam prompt pattern
      (`steam_prompt.rs:340-354`). Never show it while the Steam prompt is open; queue it after.
- [ ] Dialog `#cursor-overlay-prompt-dialog`. Text: "YoloMouse is installed. Clipline can record
      its trails and overlay cursors, which normal game capture misses. You can change this later
      in Settings → Capture." Buttons **Turn on** / **No thanks**. Escape counts as No thanks.
      Both answers save `answered = true` and `record_cursor_overlays` (true or false) in one
      save under `CLOUD_SETTINGS_SAVE_LOCK`.
- [ ] `ui_contract.rs` coverage modeled on the Steam prompt (`:5644-5729`).

### Slice 6 — Verification and docs

- [ ] Manual checks: one non-Riot game with a trail, to confirm the problem is universal.
      League Practice Tool, windowed and borderless, with a trail on. Clip with
      the setting on and off. Vanguard Passive mode. YoloMouse closed mid-recording.
      Alt-Tab to Discord, checking that no Discord content appears.
- [ ] Measure game FPS and frame-time p99 (PresentMon, or League's FPS display), GPU and VRAM
      (Task Manager) with the setting off and on. Record the results in `handoff.md`.
- [ ] Update `ddoc.md` §3 (capture) with the overlay allowlist model and privacy rationale.
      Close #326.
