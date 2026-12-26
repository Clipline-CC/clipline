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
4. Check that Clipline is recording. Within a minute, the newest folder in `~\Videos\Clipline` must hold a `.mp4.recording` file that grows over a few seconds. Clipline sometimes fails to start and doesn't try again during that game. If so, leave the game properly, start one fresh game and check again. If that one isn't recorded either, leave and report.
5. Use the Practice Tool panel to reach level 18 and put points in every ability. Walk to a quiet, open spot inside the blue base. Stay outside the fountain, because it kills enemy dummies, and off the paths minions take. Lock the camera on the champion. {{setup}}
6. Copy `{{work folder}}\plan.txt` to `run.txt` and fill in these positions as `x | y`:
   - `HOME`: that spot on the minimap. The script right-clicks it to walk back between runs.
   - `DUMMY`: open ground about 300 pixels to one side of the champion.
   - `GROUND`: a clear spot about 400 pixels to the other side, with nothing to target.
   - `REFRESH`: the cooldown refresh toggle with the panel scrolled to the top, usually `42 | 116`. It must be off when the script starts.

   Turn on the mana refill toggle in the panel, the droplet at about `42 | 213` with the panel scrolled to the top, and leave it on. Cast something and check on a screenshot that mana goes back to full. Without it, most champions run dry halfway through. Champions without mana can skip this.

   Leave the panel scrolled to the top. If the plan spawns dummies, try that block and one ability from a small plan first, labeled `check1`. Confirm with one screenshot that a dummy appeared and was hit.
7. Start the script with `-Plan run.txt -Log {{work folder}}\inputs.tsv -Gap 1500`. It takes about {{minutes}} minutes, so give the command a longer timeout. Don't click, type or take screenshots until it ends. It prints `done` or `STOPPED`.
8. Take one screenshot. If the champion died, moved far away or lost the dummy, say so. Don't rerun anything.
9. Press Escape, choose to exit and confirm **LEAVE**, usually at (834,488). That prompt is the normal way out. Get back to the client's home screen, and check that the recording in the newest folder of `~\Videos\Clipline` became a finished `.mp4`.

If step 7 stops early because the game lost focus, click the game once. The cooldown refresh toggle may have been left on, so check it on a screenshot and turn it off. Then start the script again with a plan that contains the same `[reset]` block and only the remaining tests.

# Report

The script's last line, the recording's path, whether the game exited cleanly, and anything that looked wrong. Keep it short.
