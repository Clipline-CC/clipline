# Plugins That Decide When Matches Are Recorded

**Date:** 2027-01-02
**Status:** Approved
**Builds on:** `2026-12-08-flexible-plugin-platform-design.md`, which deferred "Match-Armed `FullSession` Recording".

## Goal

Let a plugin tell Clipline when a match starts and ends, so games that keep one window through menus and matches can have full match recordings. CS2 first, then VALORANT.

## Today

- `start_match` and `end_match` only change the session folder and split marker data.
- CS2 is clamped to `replays_only`, because a full session would include the menus.

## Design

### 1. The recorder follows the plugin

With the replay buffer on, the recorder already runs while the game is open, and the plugin runs inside it. So nothing has to start earlier. When a game is set to record full matches:

- The replay buffer runs in menus, as it does now.
- `start_match` begins a full recording in the running recorder. `end_match` finishes it. The buffer keeps going.
- `start_match` during a match ends one recording and begins the next.

An earlier draft moved plugin ownership out of the recorder. That isn't needed, and it would have touched how recordings are finished and saved.

### 2. Who owns a recording

A full recording is started either by the plugin or by the user.

- A plugin never stops or splits a recording the user started.
- A recording the user starts in a menu runs on through the next matches until they stop it.
- Pressing Stop ends a match recording, and holds for that match, also if the recorder restarts. The next match is recorded again.

### 3. Restarts

After an encoder stall or a resize, the recorder starts again on the same plugin session. The plugin won't repeat `start_match`, so the session remembers that a match is running, and the new recorder continues in a new file. If the match ended in between, it doesn't.

### 4. When a plugin can't tell

A missing worker, a tripped breaker or no data in the first three minutes never starts a full recording. The replay buffer keeps running, and Clipline says once that matches aren't being recorded and why. A plugin that fails during a match leaves the recording running until the game closes, and Clipline says so.

### 5. Permission

- Manifest: `"match_recording": true`. Older Clipline versions ignore it, so CS2 stays at replays only there. Other games should set `min_clipline_version`.
- It's part of the permission snapshot. Adding it to an approved plugin asks again. The approval card says: "Can start and stop full recordings of your matches while this game is set to Full matches".
- The user still picks **Full matches** for the game. Replays only stays the default for external plugins.
- A plugin can only affect its own game while that game is open.

### 6. Log connector

`line_prefixes` match from the start of a line. VALORANT and other Unreal games start each line with a timestamp, so no useful prefix exists. Clipline can also start in the middle of a match, megabytes after the line that says so. Details are in slice 3.

## Slices

1. Match recording for plugins, including CS2's clamp: a CS2 plugin that declares `match_recording` may record full matches.
2. `clipline-plugin-cs2` declares it.
3. Log connector additions for timestamped logs and current state.
4. VALORANT as a plugin bundled with Clipline, replacing `valorant_match.rs` and `valorant_timeline.rs`. Bundled plugins need no approval, may record full matches by default, and use their first known log location without asking.

## Good to know

- CS2's `warmup` counts as a match in the current plugin, so warmup is recorded.
- A match recording ends when the plugin says so. The CS2 plugin ends the match at `gameover`.

## Not included

Plugins that save clips by themselves, plugins that capture other windows, and League's game-type gate, which keeps working as it does.
