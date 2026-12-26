# Goal

Play one League of Legends Practice Tool game as {{champion}} on this Windows PC while Clipline records it. Run the tests below, leave the game, then report what you sent. Someone else checks the recording, so don't analyze casts or guess causes.

# Limits

- One Practice Tool game, alone. Never queue for matchmaking. No chat, friends, store, loot or account settings.
- Ordinary input only: windows-mcp or `input.ps1`, window focus and screenshots. No game memory, injection, drivers or hooks. Don't touch Vanguard. If input is blocked or an anti-cheat warning appears, stop and report the exact text.
- Don't change League or Clipline settings or keybinds.
- Don't edit, build or commit anything in the repo. Don't delete recordings. Write only to `{{work folder}}`.
- Don't kill Clipline, Riot or League processes, and don't start a second game.
- Don't use Skydive or the ChatGPT app.
- If {{champion}} isn't available, or a login or update prompt appears, stop and report.

# Tools

Scripts are in `{{skill folder}}\scripts`. Run them with `powershell.exe -NoProfile -ExecutionPolicy Bypass -File`.

- `game-window.ps1`: window size, graphics errors, overlays and held modifier keys. `-Restore` minimizes and restores the game once.
- `input.ps1 -Plan <file> -Label <test> -Log {{work folder}}\inputs.tsv`: sends keys with exact timing and logs them. It stops if the game isn't focused, and says so. Use it for **every** ability press, and always with this log. Plan lines are `delay_ms | action | args`, with each delay counted from the line before:

  ```
  0 | move | 1130 | 470
  1000 | key | W | 60
  1700 | key | W | 60
  ```

- `burst.ps1 -Out <png> -DurationMs 5000`: contact sheet of the ability bar with times. Start it in the background right before a plan.
- windows-mcp for screenshots and for clicks in the client and menus. If it isn't connected, run `o2ctl mcp reconnect windows-mcp` and allow 30s. Don't send modifier shortcuts through it. One left Ctrl stuck.

On this PC the game is 1920x1080. These positions worked before, but check them on a screenshot first: the cooldown refresh toggle in the Practice Tool panel is at (42,116), and **LEAVE** in the exit prompt is at (834,488).

# Start

1. Take a screenshot and confirm you can see it. Run `game-window.ps1`. If anything is listed as always on top, stop and report.
2. Read League's keybinds. If Q, W, E, R, D or F are remapped, stop and report.
3. Start the Practice Tool game with Flash and Ignite. Don't bring other windows forward while it loads, because it uses exclusive fullscreen. windows-mcp's screenshots cover the whole screen for a moment, so don't take any from the end of champion select until the game window is up. In the game, use `burst.ps1` or a plain CopyFromScreen capture.
4. Run `game-window.ps1`. The game window must be about 1920x1080 with no new graphics errors. If it's 1x1 or errors keep coming, use `-Restore` once. If that fails, stop and report.
5. Check that a `.mp4.recording` file is growing in the newest folder of `~\Videos\Clipline`.

# Calibrate before testing

{{rank 1 tests, or "None"}} come first, before you level up. Then reach level 18 and place a target dummy.

Run each ability once, and each recast once, with `burst.ps1` running. Compare the contact sheet with the expected result in the test list. If a recast didn't happen, or an effect ended before your press, adjust the time and try again until it works. Use the corrected times in the tests. Label these runs `cal-<test>`.

# Tests

Repeat each 3 times. Label every run with its letter and number, such as `B2`. Leave 4s between runs.

Use normal cooldowns and mana. You may switch cooldown refresh on and off between runs, but it must be **off** during them. Keep the champion alive, clear of minions where possible, and in the same spot for each repeat.

{{tests: letter, setup, keys with times, expected icon change}}

If something still fails after two corrected attempts, skip it and say so.

Minions can win the game if it runs long. One session ended that way after 32 minutes, before its last tests. Run the tests in the order given, and stop minions from spawning if the Practice Tool panel offers it.

# Leave

Press Escape, choose to exit, and confirm **LEAVE**. That prompt is the normal way out, not a warning. Get back to the client's home screen, then check that the recording became a finished `.mp4`.

# Report

- Did the game exit cleanly, and is the recording finished? Give its path.
- Per test: runs sent, times changed after calibration and why, and anything that looked wrong.
- Tests skipped, and why.
- Result of a last `game-window.ps1` run, including held keys.

Say "sent", not "cast". No code changes.
