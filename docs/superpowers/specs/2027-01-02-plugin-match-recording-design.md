# Plugins That Decide When Matches Are Recorded

**Date:** 2027-01-02
**Status:** Proposed
**Builds on:** `2026-12-08-flexible-plugin-platform-design.md`, which deferred "Match-Armed `FullSession` Recording".

## Goal

Let a plugin tell Clipline when a match starts and ends, so games that keep one window through menus and matches can have full match recordings. CS2 first, then VALORANT.

## Today

- The recorder thread starts the plugin (`service::spawn`), so no plugin runs while Clipline decides whether to record.
- `start_match` and `end_match` only change the session folder and split marker data.
- CS2 is therefore clamped to `replays_only`.

## Design

### 1. Plugins live as long as the game

`PluginSessionController` moves from the recorder thread to `RuntimeInner`, next to `active_game`. It starts when the game is detected and stops when the game closes, the plugin is disabled or its settings change. Each recorder borrows it.

The pieces exist: it already survives recorder restarts within a session and re-anchors its clock with `reanchor_recording_origin`. New work: several recordings per controller, and a save flush that finishes after a recorder ends while the controller lives on.

### 2. Match state

The controller keeps one value, updated from `start_match` and `end_match`:

| State | Meaning |
|---|---|
| `Unknown` | Nothing received yet |
| `Outside` | The plugin is running and reports no match |
| `InMatch` | Between `start_match` and `end_match` |

A plugin that receives data but never sent `start_match` is `Outside`. CS2 sends a heartbeat every 30 s in menus too, so this works for it.

### 3. Recording follows the state

Only for plugins that declare it, and only in the new **Full matches** mode:

- `Outside`: the replay buffer runs as today, with no full recording.
- `InMatch`: the recorder that is already running starts a full session (`Cmd::StartFullSession`). `Outside` stops it. No recorder restart, so the buffer survives and the start is immediate.
- **Replays only** is unchanged and stays the default.
- Manual recordings are never started, stopped or split by a plugin.

### 4. When a plugin fails

A missing worker, a tripped breaker or 3 minutes of `Unknown` never starts a full recording. The replay buffer keeps running, and Clipline says that matches aren't being recorded and why. A crash during a match keeps recording until the worker reports again or the game closes.

### 5. Permission

- Manifest field: `"match_recording": true`. Requires `min_clipline_version`.
- The approval card says: "Can start and stop full match recordings while this game is open." Adding it to an installed plugin requires approval again.
- The user still has to choose **Full matches**. A plugin can't record another window, or record while its game is closed.

### 6. Log connector

`line_prefixes` match from the start of a line. VALORANT and other Unreal games start each line with a timestamp, so no useful prefix exists. Add `"line_format": "unreal"`: the host parses `[time][frame]`, matches prefixes after it, and passes the time along. Markers then use the game's own timestamps.

`backscan_bytes` is capped at 64 KiB, but Clipline can start mid-match, megabytes after the line that says so. Add a bounded `state_prefixes` list: the host scans the whole file once and forwards only the last matching line for each.

## Slices

1. Controller lifetime. No visible change, CS2 fixtures stay green.
2. Match state, **Full matches** mode, permission, failure notice.
3. CS2: lift the clamp for plugins that declare `match_recording`, and release `clipline-plugin-cs2` with it.
4. Log connector additions.
5. VALORANT as a plugin bundled with Clipline. Remove `valorant_match.rs` and `valorant_timeline.rs` once it matches them on the same logs.

Each slice is its own PR. Slices 1 to 3 are useful without 4 and 5.

## Open decisions

- Whether VALORANT ships built in until slice 5, or waits for it.
- Whether the plugin in slice 5 is bundled, or installed like CS2.

## Risks

- Slice 1 touches recorder shutdown and save flushing, where mistakes lose recordings. It needs tests for stop, crash, resize and quit while saving.
- The worker process runs while the game is open, not only while recording. Measure its memory and CPU in menus.
- CS2's `warmup` phase counts as a match in the current plugin, so warmup would be recorded.

## Not included

Plugins that save clips by themselves, plugins that capture other windows, and League's game-type gate, which keeps working as it does.
