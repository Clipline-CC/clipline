# Goal

Play one short League of Legends Practice Tool game as {{champion}} on this Windows PC while Clipline records it. A script sends all the test keys. Your job is to set the scene, start the script, and leave. Aim to finish in under ten minutes. Don't analyze casts, calibrate abilities or repeat tests.

# Limits

- One Practice Tool game, alone. Never queue for matchmaking. No chat, friends, store, loot or account settings.
- Ordinary input only: windows-mcp or `input.ps1`, window focus and screenshots. No game memory, injection, drivers or hooks. Don't touch Vanguard. If input is blocked or an anti-cheat warning appears, stop and report the exact text.
- Don't change League or Clipline settings or keybinds.
- Don't edit, build or commit anything in the repo. Don't delete recordings. Write only to `{{work folder}}`.
- Don't kill Clipline, Riot or League processes, and don't start a second game.
- Don't use Skydive or the ChatGPT app.
- If {{champion}} isn't available, or a login or update prompt appears, stop and report. The client may show penalty tags. Those are known and fine.

# Tools

- Scripts are in `{{skill folder}}\scripts`. Run them with `powershell.exe -NoProfile -ExecutionPolicy Bypass -File`.
- `game-window.ps1` reports the window size, graphics errors, overlays and held modifier keys. `-Restore` minimizes and restores the game once.
- windows-mcp clicks and screenshots. If it isn't connected, run `o2ctl mcp reconnect windows-mcp` and allow 30s. Don't send modifier shortcuts through it. Its screenshots cover the whole screen for a moment, so take none from the end of champion select until the game window is up. In the game, capture the screen with PowerShell's CopyFromScreen.

The game runs at 1920x1080. Combine steps into as few tool calls as you can.

# Steps

1. Run `game-window.ps1`. Apart from `windows-mcp-flash`, nothing should be always on top. If something is, stop and report.
2. Start a Practice Tool game as {{champion}} with Flash and Ignite.
3. When it loads, run `game-window.ps1`. If the window isn't about 1920x1080, or graphics errors keep coming, use `-Restore` once. If that fails, stop and report.
4. Use the Practice Tool panel to reach level 18 and put points in every ability. Lock the camera on the champion. {{setup}}
5. Take one screenshot. Copy `{{work folder}}\plan.txt` to `run.txt` and replace `DUMMY` with the dummy's screen position as `x | y`, `GROUND` with a clear spot about 400 pixels from the champion on the other side, and `REFRESH` with the cooldown refresh toggle in the panel, usually `42 | 116`. That toggle must be off now.
6. Start the script with `-Plan run.txt -Log {{work folder}}\inputs.tsv`. It takes about {{minutes}} minutes, so give the command a longer timeout. Don't click, type or take screenshots until it ends. It prints `done` or `STOPPED`.
7. Take one screenshot. If the champion died, moved far away or lost the dummy, say so. Don't rerun anything.
8. Press Escape, choose to exit and confirm **LEAVE**, usually at (834,488). That prompt is the normal way out. Get back to the client's home screen, and check that the recording in the newest folder of `~\Videos\Clipline` became a finished `.mp4`.

If step 6 stops early because the game lost focus, click the game once and start it again with a plan that contains only the remaining tests.

# Report

The script's last line, the recording's path, whether the game exited cleanly, and anything that looked wrong. Keep it short.
