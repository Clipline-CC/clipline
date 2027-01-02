# Clipline — Development Handoff

> For a fresh Claude Code session (or human) continuing this project.
> **`ddoc.md` is the single source of truth** for product/architecture decisions. This file is
> the bridge: where the project stands, how it's built, what bit us, and what's next.

## Desktop builds

`cargo run -p clipline-app` keeps the default Tauri shell. `npm ci` followed by `npm start` builds the Electron recorder and worker in `target/electron`, separate from Tauri's executable. The Electron installer bundles Chromium instead of WebView2. Both use the same settings, media and recorder lock. Quit from the tray before changing builds. See [release updates](docs/release-updates.md) for the three installer families.

The packaged Electron recorder is `resources/target/release/clipline-recorder.exe`, distinct from Tauri's `clipline-app.exe`. Both updaters require the channel URL and signed installer filename to match the current build. The interactive uninstallers default to keeping shared data. For a local release-build comparison, redirect `APPDATA`, `LOCALAPPDATA`, browser data and media to disposable directories and set `CLIPLINE_SKIP_AUTOSTART=1` for the test processes: redirecting profile folders alone does not isolate the Windows startup registry.

Windows installer checks: use a clean guest without the VC++ redistributable or system WebView2. Verify the plugin worker handshake as well as the first window. Standalone should run `wv2/msedgewebview2.exe` under the install directory; Electron should not start WebView2 at all. Check that switching builds transfers startup ownership and removing the inactive build leaves it intact. A damaged installation can be removed with **Keep data**. Repair it first if you want the uninstaller to remove shared settings or recordings.

## Checkpoint (2027-01-02) VALORANT is a bundled plugin

- VALORANT comes as a worker plugin in `apps/clipline-app/plugins/valorant`, built into the app by `bundled_plugins.rs`. It's on by default, needs no approval and records full matches. It replaces the native `valorant_match.rs` and `valorant_timeline.rs`.
- It follows the game's own `ShooterGame.log`. `Broadcasting state changed to InGame` starts a match, and any state except `TransitionToInGame` ends it. Nobody has to confirm the log: bundled plugins use their first known location.
- The replay buffer now runs in VALORANT's menus too, like for CS2. The native version didn't see the window there at all.
- If the worker fails or no matching line arrives within 3 minutes, matches aren't recorded in full and Clipline says so. The native version recorded everything in that case. After a Riot patch, look at the prefixes in the manifest first.
- An installed plugin that claims `VALORANT-Win64-Shipping.exe` goes before the bundled one.
- Until VALORANT has settings of its own, `GameSettings::normalize` copies the on/off state and mode of an existing custom rule for it.
- Markers: barriers dropping, round ends, match over, and `BombInteractionBuff_C` for spike attempts, plus map and agent. The log has no kills, deaths, scores or round winners, and doesn't say whether a spike attempt was a plant or a defuse, or was finished. New maps and agents go into the tables in `transform.js`.
- The worker parses plugins on a thread with an 8 MiB stack. In a debug build, the 1 MiB main thread overflowed on this plugin.
- A failed step is skipped, except for the one with `state_lines`. That one runs again once, because nothing later says that a match is already running. If it fails twice, Clipline says that the current match may not be recorded in full, and a Stop holds until the plugin itself reports a match or a menu. The plugin sends `end_match` the first time it sees a menu state for that. Right after a build or update, the worker's first start can take seconds while Windows scans it.
- `state_prefixes` ask for `InGame` and the menu states by name. Other lines start the same way, and while reconnecting the newest state is `TransitionToInGame`, which doesn't tell.
- An installed VALORANT plugin replaces the bundled one even while it's turned off.
- Checked live in the app with a stand-in `VALORANT-Win64-Shipping.exe` and a log made of real lines: Clipline started 4 MB into Basic Training, then a made-up match on Haven whose last three lines came at once. Not checked in a real match since it became a plugin. The native version was checked in Basic Training.

## Checkpoint (2027-01-02) Nightly 1.1.14 published

- [Nightly 1.1.14](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 08:08 UTC. It fixes folder exports that failed on trims with an empty audio track (#652) and updates zbus and zvariant (#651). Stable remains at 1.1.2.
- At publication, `nightly-v1.1.14` and `nightly` both pointed to `66ae88363a0d9db8cb0b5f21a1ff15829e6b84dd` (#654).
- [Run 53268144491](https://github.com/Clipline-CC/clipline/actions/runs/53268144491) was the first release with the parallel build workflow (#653). It passed on its first attempt, with signing approved under Dain's Nightly request, and took 21 minutes instead of 41 for 1.1.13. Builds took 12.5 minutes side by side, and packing and signing took 5.
- All three installation checks passed. A separate public download matched all ten GitHub SHA-256 digests, and `verify-release-update.ps1` validated each installer against its manifest and the embedded public key.
- Standalone is 463 MB with bzip2. It bundles WebView2 159.0.4402.78, due for review January 31, 2027. Playback wasn't checked again, because that runtime is the same as in 1.1.13.

## Checkpoint (2027-01-02) Plugins can record full matches

- A plugin with `"match_recording": true` can offer **Full matches**. `start_match` and `end_match` then start and finish a full recording in the running recorder, while the replay buffer keeps running in menus. Spec: `docs/superpowers/specs/2027-01-02-plugin-match-recording-design.md`.
- `service/match_recording.rs` decides when to start and stop. A match never stops or splits a recording the user started. Stop holds for the running match only.
- In settings it's still `full_session`. `options_for` turns that into `record_matches` for these plugins, so they never get a recording that includes the menus.
- The permission needs approval, also when an installed plugin adds it. Replays only stays the default.
- Checked with the real CS2 plugin, a stand-in `cs2.exe` window and hand-made GSI posts: warmup to `gameover`, Stop during a match, a manual recording across a match, and closing the game mid-match. Not checked in a real CS2 match.
- CS2 stays limited to replays until `clipline-plugin-cs2` declares it. That plugin counts warmup as part of the match and ends it at `gameover`.

## Checkpoint (2027-01-02) Faster release workflow

- Nightly and Stable share `_build-release.yml` (#653). A `validate` job checks the tag, version and WebView2 review first. Then the regular, standalone and Electron apps build side by side, each on its own clean GitHub runner. Review all three `clipline-<channel>-unsigned-*` artifacts and the notes before signing.
- The two Tauri jobs compile against an empty plugin worker path. The real worker is built and verified in the Electron job.
- Nightly packs the standalone installer with bzip2 (`tauri.bzip2.conf.json`). That took 132 s instead of 650 s and made it 463 MB instead of 367 MB. Stable keeps LZMA.
- An unsigned [trial run](https://github.com/Clipline-CC/clipline/actions/runs/53264498052) built in 13.4 minutes instead of 22, on slower runners than 1.1.13 got. Signing and publishing weren't part of it.

## Checkpoint (2027-01-02) Faster League combo analysis

- An 18-minute 720p60 recording with casts in every block takes 10.6 s instead of 40.5 s on a Ryzen 9 7940HS. About 90% of that is H.264 decoding, so the time grows with length and resolution.
- Casts are identical to the previous version in 171 recordings, one per champion, 13 hours in total.
- One FFmpeg reads up to eight neighboring blocks. Blocks overlap, so separate passes decoded the same frames again. Stretches get shorter towards the end, so that all workers finish together (`next_stretch` in `library/casts.rs`).
- A block whose ability bar shows late reads on in the same pass, and no longer starts a second one.
- The worker count comes from the CPU, and FFmpeg runs below normal priority. The **Background analysis** setting is gone. Analysis still waits while a game is open or a full session is recording.
- Hardware decoding gives the same pixels, but was slower than the CPU on a Radeon 780M, also when both ran together.

## Checkpoint (2027-01-02) Nightly 1.1.13 published

- [Nightly 1.1.13](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 06:30 UTC. It replaces Library groups with folders and makes their exports much faster (#648), fixes League combos in cloud uploads and after replay renames (#647), and adds the license files (#642). Stable remains at 1.1.2.
- At publication, `nightly-v1.1.13` and `nightly` both pointed to `7a4d0970cf74eba5ce08c7d8df898696345ec072` (#649).
- [Run 53256320800](https://github.com/Clipline-CC/clipline/actions/runs/53256320800) passed on its first attempt, with signing approved under Dain's Nightly request. All three installation checks passed. A separate public download matched all ten GitHub SHA-256 digests, and `verify-release-update.ps1` validated each installer against its manifest and the embedded public key.
- Standalone bundles WebView2 159.0.4402.78, due for review January 31, 2027. The dev build on that runtime played a 20-second H.264/Opus clip to its end, with 5 of 1,287 frames dropped, and the codec probe found H.264 and AV1 but not HEVC. Playback was not checked in the packaged standalone app.
- The `rustsec` check failed on #649 because of RUSTSEC-2026-0740, RUSTSEC-2026-0741 and RUSTSEC-2026-0752 in `zbus` 5.19.1 and `zvariant` 5.15.1. It isn't a required check, and no Clipline build contains either package. `zbus` 5.19.3 and `zvariant` 5.15.2 fix them.

## Checkpoint (2027-01-02) Log plugins for Unreal Engine games

- `"line_format": "unreal"` compares `line_prefixes` with what follows the UTC time and frame in Unreal logs. The plugin gets the whole line, so it can use the time.
- `state_prefixes` finds the newest line of each kind anywhere in the last 64 MiB and sends them once as `state_lines`. That's how a plugin knows a match is running when Clipline starts late. `plugin_connectors/log_state.rs` searches backwards, and the tail continues right after it.
- The state is skipped if the log is older than the running game. That run may have crashed in a match.
- Both are part of the approved permissions. Older Clipline versions reject a manifest that uses them, so those plugins need `min_clipline_version`.

## Checkpoint (2027-01-01) Folders replace Groups

- Groups are folders now. They can be empty, renamed, pinned above the Library and favorited. Clips move in by drag and drop, and a folder opens in place of the Library view. Plan: `docs/superpowers/plans/2027-01-01-folders.md`.
- Old groups need no migration. Membership is still `group` in each clip's `.clipline.json`. The folder's own settings are in `.clipline-folders.json` in the media root.
- A favorite folder protects its clips from auto-delete. Other folders don't.
- **Export as group** creates an ordinary clip. The old group videos were hidden and deleted whenever the group changed. They show up in the Library now and stay there. Clips with matching video are joined without re-encoding, so 26 minutes take about 12 seconds. The rules for mixed folders are in `ddoc.md`.
- The playlist player, its rail and **Add to group** in Trim are gone.
- UI rules are in `ui/folder-core.js`, and the DOM side is in `ui/library-folders.js`.

## Checkpoint (2026-12-29) Nightly 1.1.12 published

- [Nightly 1.1.12](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 05:26 UTC. Clipline now recognizes YoloMouse launcher aliases such as `YmHappyPanda.exe` when recording cursor effects (#644). Stable remains at 1.1.2.
- At publication, `nightly-v1.1.12` and `nightly` both pointed to `bead8191fa5ad7232b8fd553d8d5a4ef4bc44577` (#645). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 52445906933](https://github.com/Clipline-CC/clipline/actions/runs/52445906933) passed on attempt three after separate Windows failures in the MFT event pump and clip metadata cache tests. All three installation checks passed. Independent public downloads matched all ten GitHub SHA-256 digests, and the updater verifier validated each installer against its manifest and the embedded public key.
- [Standalone playback](https://github.com/Clipline-CC/clipline/actions/runs/52449546523) on the staged unsigned app used WebView2 159.0.4402.78, due for review January 28, 2027. H.264/Opus and AV1/Opus each played all 36 frames without drops. The probe excluded HEVC, which produced audio but no video on that runner.
- Dain approved signing despite two inaccurate PR titles in the generated notes: the lockfile pins Tokio 1.54.2 and thiserror 2.0.27, not 1.55.0 and 2.0.24.

## Checkpoint (2026-12-28) Nightly 1.1.11 published

- [Nightly 1.1.11](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 11:56 UTC. It adds League combo detection for every champion (#619 to #632) and retries after a failed recording start or restart (#620, #628). Stable remains at 1.1.2.
- At publication, `nightly-v1.1.11` and `nightly` both pointed to `1410f96b2e331650ff97f093fe9193bd96787209` (#633). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 52278654274](https://github.com/Clipline-CC/clipline/actions/runs/52278654274) passed, with signing approved under Dain's Nightly request. All three installation checks passed and the published release has ten assets. A separate download matched every GitHub digest, all three installers have a valid timestamped signature, and each manifest carries its installer's signature.
- Standalone bundles WebView2 159.0.4402.78, due for review January 27, 2027. The dev build on that runtime played an H.264/Opus clip to its end, with 9 of 334 frames dropped, and the codec probe enabled H.264 and AV1. Playback was not checked in the packaged standalone app.
- The `rustsec` check failed on #633 because of RUSTSEC-2026-0724 in `zbus` 5.16.0. It isn't a required check. `zbus` is only in `Cargo.lock`, as a Linux dependency of `tauri-plugin-single-instance`, which Clipline only uses on Windows. No Clipline build contains it. `zbus` 5.19.1 fixes the flaw.

## Checkpoint (2026-12-27) Spells on allies

- Sixteen champions were tested on an allied dummy in the Practice Tool, which counts as an ally for every spell tried. Fifteen worked as they were. See the champion files in `.agents/skills/league-champion-combos/references/status`.
- Yuumi's W onto an ally wasn't counted. The icon only goes dark while she jumps and comes back tinted blue. It has a rule of its own now, `Attach` in `hud/attach.rs`. Her Q while attached uses `Channel`, because its cooldown only starts when the missile ends.
- Spells that need a target make the champion walk into range first. Combo only waited 0.5s for them, so it missed a Darius R after a kill. 73 such spells use the new `Targeted` rule now, which waits up to 2s.
- Yasuo Q right after its cooldown was missed or counted from an earlier press. The white flash at the end of a cooldown no longer looks like a cast in the `Drop` rule. Detector version 55.
- Irelia Q resets with a yellow burst when it kills, and the next Q hides under it. It has its own rule now, `Chain` in `hud/chain.rs`. Rek'Sai R uses `Targeted`, because it takes up to 0.5s. Detector version 56.
- Bel'Veth R on a coral counts now. The cooldown only shows after she has eaten it, 1.1s after the press.
- With Kha'Zix's evolve buttons above the abilities, the detector could lose the ability bar and miss every cast. `Layout::find` accepts a covered top edge now if all dividers and the health bar are visible. Detector version 57.
- Yuumi W counts from ally to ally and after a walk into range, Taliyah's second R counts when she rides the wall, and Zac Q counts when its icon flickers. Detector version 58.
- Still open: enemy bots, for example resets on a kill (#617), and real matches (#618).

## Checkpoint (2026-12-26) Retry failed recorder starts

- Since December 27, this also covers the restart after an encoder stall. It used to fail once and give up, because the recorder had already recorded something. `Event::Restarting` marks the new start.
- [Plan](docs/superpowers/plans/2026-12-26-recorder-start-retry.md). A recorder that ends before it recorded anything now starts again after 1, 2, 4, 8, 15 and 30 seconds, as long as the same game is active and should be recorded. Before, one failed start left the whole match unrecorded. If all six retries fail, a notification says so.
- The error is held back while retries are left. It goes to the log as `recorder_error`, followed by `recorder_start_retry` or `recorder_start_abandoned`.
- A start counts as successful once the first video segment exists. While a retry is pending the app shows as waiting, so Stop cancels it. A full session started by hand stays a full session.
- `plan_after_failed_start` in `app/runtime.rs` decides, and `resume_after_failed_restart` does the restart. A new game, changed settings, Stop, quitting or a full library cancels the retry. Other errors after recording has started are not retried.
- The first failure was `capture init failed: The parameter is incorrect. (0x80070057)`, a second after League opened in exclusive fullscreen. The cause is unknown.

## Checkpoint (2026-12-25) Nightly 1.1.10 published

- [Nightly 1.1.10](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 09:24 UTC. It adds Aatrox Q stages, Ahri W and R detection and E-Flash order (#432), plus faster clip posters and audio previews (#431). Stable remains at 1.1.2.
- At publication, `nightly-v1.1.10` and `nightly` both pointed to `1366c7230d3372014013ea96bdc25a1518e63742` (#433). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 51758102657](https://github.com/Clipline-CC/clipline/actions/runs/51758102657) passed after Dain approved signing. All three installation checks passed and the published release has ten assets. A separate download confirmed the publisher, timestamp, version and updater URL of each installer, and that each manifest carries its installer's signature.
- Standalone bundles WebView2 159.0.4402.78, due for review January 24, 2027. The dev build on that runtime played the end of an H.264/Opus clip without drops, and the codec probe enabled H.264 and AV1. Playback was not checked in the packaged standalone app.
- From now on, Dain's request for a new Nightly also covers approving `release-signing`. Stable still needs his own approval.

## Checkpoint (2026-12-26) Champion screening

- All champions in `league-abilities.csv` have had at least one scripted Practice Tool game. From Akshan on, each has its own pull request, all merged into `develop`. The last part, Braum (#454) to Locke (#610), went in through #619, which also has the review fixes for the whole stack. Each champion also has a file in the skill's `references/status`. #564 (late frames losing key presses) is merged too. Everything was checked at level 18 with dummies, so real matches are the next thing to test.
- The new rules live in `league_combo/hud/`: `rearm.rs`, `channel.rs`, `charges.rs`, `charge.rs`, `lock.rs`, `rappel.rs`, `toggle.rs`, `curtain.rs`, `drop.rs`, `tint.rs`, `blink.rs`, `possess.rs`, `ferocity.rs`, `veil.rs`, `cards.rs`, `finale.rs` and `swapback.rs`. `scripts/league-ability-editor.cjs` explains each one. The most common fix is `Windup`, for spells whose cooldown starts more than 0.45s after the press.
- The detector version is now 54. Slow spells have their usual time from press to cooldown in `league-cast-times.csv`, measured from the recordings. The press that fits it best counts, so mashing and failed presses no longer change the order. The ability bar keeps its position while its top rail is clear, even if gold borders hide the lines between icons. Flash and Ignite also count when the video shows their cooldown in washed-out colors. Casts are assigned to their 12s block when the scan of the block ends, by whole frames, because a later cast can move an earlier one.
- Everything was checked at level 18 in the Practice Tool, never in a real match. Known gaps are tracked in issues: missed casts (#615), wrong or misordered casts (#616), untested situations (#617) and real matches (#618).
- The `league-champion-combos` skill now screens a champion with one scripted Practice Tool game of about ten minutes. `input.ps1` plays a whole list of tests, and `review()` in `hud.mjs` flags presses whose icon reaction doesn't match the detected casts. Only champions with problems get a longer game.
- The ability bar is now found when its gold rail fades over pale ground and the D icon washes out part of its divider. Without this, a cast in the first second of a 12s block could be lost. It came from Ambessa.
- Cooldowns behind charge, cost and timer digits now count, using the icon's left corners, which stay clear of text. A cooldown that fades in over a few frames counts too. Both came from Amumu.
- A spell cooldown now counts at a score of 58 instead of 62, and one half-drawn frame before it no longer hides it. All of these affect every champion, so detector version 9 offers **Update combos** on older clips. This found one more Alistar Q. The two Akshan and two Akali recordings are unchanged.
- Aphelios has his own ability bar, found by `Layout::find_weapons`. A W cast is his weapon orb changing color, and a Severum Q is the icon staying dim. A blurry `5:00` on Flash is read more reliably for everyone. The detector version is now 12.
- Anivia Q uses a new `Rearm` rule for spells whose second cast is locked for a moment. The first cast shows no blue, only a gray icon and a white flash. A cooldown that takes a few frames to become clear now keeps the time and key press of its first frame. The detector version is now 11.
- Alistar uses the default rules.

## Checkpoint (2026-12-25) Akshan combos

- [Plan](docs/superpowers/plans/2026-12-25-akshan-combos.md). Akshan Q, W and E use the new `Boomerang`, `Camouflage` and `Swing` rules in `hud/akshan.rs`. None of them show a steady cooldown when cast. An unused hook, a hook that misses terrain, a swing that ends by itself and camouflage running out don't count as casts.
- The HUD took at least 0.063s to react to a key. A change that follows a press sooner is treated as an effect that ended by itself.
- Ultimates with a cooldown of a minute or more can show a `1:10` timer that leaves only 39% of the icon blue. They now count from 35% with bright digits. Summoner timers need one bright pixel fewer. Both affect every champion, so detector version 7 offers **Update combos** on older clips.
- Checked against two Practice Tool recordings. The rules were tuned on the first, which went from 23 to all 57 casts. On the second, which they had not seen, they found 143 of 148 with no phantoms. After fixing those five they find all 148. The Akali recordings still give 74 and 19. Not checked in a real match, at other HUD scales, or on other champions' recordings. Only W was checked at a low rank.
- The `league-champion-combos` skill in `.agents/skills` covers this whole process.

## Checkpoint (2026-12-25) Akali combos

- [Plan](docs/superpowers/plans/2026-12-25-akali-combos.md). Akali E uses the new `MarkDash` rule in `hud/mark.rs`. E1 is timed when the throw icon goes away, because a hit usually shows one blue frame and a miss turns blue about 0.6s later. A mark that expires as E is pressed no longer counts as a dash.
- Q uses the new `Queued` rule: 0.85s for presses held behind a dash or cooldown, while a direct Q still sorts ahead of a later Flash. W reuses `DarkActivation`. R uses `Aim`, whose 3s window covers walking into range.
- Summoner timers now need 20% blue instead of 25%, since a 5:00 Flash hid too much of the icon. That affects every champion, so detector version 5 offers **Update combos** on older clips.
- Checked against two Practice Tool recordings at level 18: 74 of 74 casts (was 31, plus a phantom) and 19 of 19. The second includes E-Flash, E during R1 and a full combo. Not checked in a real match, at low levels, at other HUD scales, or on other champions' recordings.

## Checkpoint (2026-12-24) Ahri W and R, E-Flash order

- Ahri W and R use the new `DarkActivation` rule. It times the cast when the icon goes dark and confirms it with the gold border. W's cooldown can't be used because it starts when all three flames hit or when they expire. R's full cooldown starts after the last dash or timeout.
- An ability pressed before D or F but confirmed after it now sits one frame before that summoner spell, so E-Flash no longer reads as Flash-E. This covers `Standard` and `DarkinBlade` slots. Detector version 4 offers **Update combos** on older clips for every champion.
- If the ability key is pressed on both sides of the Flash, the later press can win and the order stays Flash-E. Three likely cases turned up among 203 nearby pairs in 69 clips.
- The Ahri Practice Tool clip went from 9 to all 14 casts. Seven other clips kept every cast, and five of them had mid-cast Flashes reordered. Ahri has not been checked in a real match, including extra R dashes from takedowns or crowd control during R.

## Checkpoint (2026-12-24) Aatrox Q stages

- The combo strip and burn-in show separate art for Aatrox Q1, Q2 and Q3. The `DarkinBlade` rule reads the gold recast border and the `2` badge while Q is off cooldown. Cast times are unchanged.
- The gold border drains up the left side, then along the top left corner. The stage holds until both are gone, so a late recast keeps its icon. Level-up arrows also put gold at the top, so the top alone never starts a recast.
- Saved casts store an optional `variant` index into `Profile::alternates`. Only Aatrox clips offer **Update combos**, because only their rules key changed.
- Checked against the one local Aatrox recording, a Practice Tool session. All 28 casts kept their times and all 13 Q stages matched the HUD. Other HUD scales are only covered by synthetic frames at the default scale.

## Checkpoint (2026-12-24) First clip review

[Plan](docs/superpowers/plans/2026-12-24-first-clip-review.md). FFmpeg launches still require a verified runtime, but the files stay open without write or delete sharing for a minute after the last launch, so repeated launches skip the 142 MB hash. Each launch rechecks the folder listing and file identities. `ffmpeg_runtime::pins::suspend()` must be taken inside `publish_when_idle` before renaming the runtime folder. Anything else that needs to replace or delete that folder has to wait out the minute or close Clipline.

Review audio files for Clipline's own Opus recordings are copied in process and no longer need FFmpeg. Other files still use it, including Opus with output gain or a channel mapping.

Gallery posters still run one at a time, now with two decoder threads and one filter thread. Across 12 matched seeks per resolution on synthetic H.264 replays, the JPEGs were byte-identical. At 4K, median extraction time fell from 533 to 344 ms while median peak FFmpeg working set rose from 110 to 130 MiB. Keep the gallery concurrency limit when tuning this tradeoff.

`benchmark_first_clip_review` and `benchmark_ffmpeg_encoder_detection` are opt-in. They write only to temporary folders and read the managed runtime under `LOCALAPPDATA`. The `record_bench` example measures recorder CPU with synthetic video and audio, and `--out` writes the clip for the review benchmark. On the development PC, H.264 through AMF used 30–44 ms of CPU per second at 1080p60. Each Opus track added roughly 25–50 ms. Neither changed here.

## Checkpoint (2026-12-24) Nightly 1.1.9 published

- [Nightly 1.1.9](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 07:11 UTC. It adds the WebView2-free Electron installer alongside regular and standalone Tauri, plus shared performance improvements (#428). Stable remains at 1.1.2.
- At publication, `nightly-v1.1.9` and `nightly` both pointed to `46afec2eab7600f3266955d78008b88c05142b5a` (#429). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 51526059243](https://github.com/Clipline-CC/clipline/actions/runs/51526059243) passed after Dain approved signing. All three installation checks passed and all ten public downloads matched the staged assets. Independent verification confirmed the publisher, timestamp, updater URL and signature for each installer.
- Standalone bundles WebView2 159.0.4402.78, due for review January 23, 2027. The staged build played H.264, HEVC and AV1 samples with Opus through the end. The app probe enabled H.264 and AV1.
## Checkpoint (2026-12-20) Nightly 1.1.8 published

- [Nightly 1.1.8](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped December 20 at 23:04 UTC. It includes December decorations (#424) and the replay and library improvements (#425). Stable remains at 1.1.2.
- Both `nightly-v1.1.8` and the rolling tag pointed to `da1a9c99740f1df083bea47cb44cc416c3981930` (#426). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 50689133194](https://github.com/Clipline-CC/clipline/actions/runs/50689133194) passed after Dain approved signing. Both installation checks passed. All seven public downloads matched the signed build. Both installers passed Authenticode and timestamp checks. Both updater manifests and signatures verified, and the signatures rejected altered bytes.
- Standalone now bundles WebView2 159.0.4402.72, due for review January 19, 2027. The staged runtime played all 45 frames of each H.264, HEVC and AV1 sample with Opus. The app probe enabled H.264 and AV1.

## Checkpoint (2026-12-18) Replay and library performance

[Plan](docs/superpowers/plans/2026-12-18-recording-library-performance.md). F6 snapshots the selected GOPs and pending tail. One ordered finalizer checks quota, resolves filenames, muxes and publishes. It accepts one waiting save and warns on overflow. Disk replay uses a bounded writer and keeps files referenced by outstanding saves alive across eviction and recorder shutdown. Prolonged disk stalls can still back up capture. Full-session quota checks remain independent.

Gallery refreshes coalesce, reuse unchanged non-plugin marker summaries within a 16 MiB source-byte budget and retry osu! jobs only when a pending file is present. Completed and outdated combo checkpoints are skipped on subsequent scans until source or checkpoint stamps change. Opening a clip and explicit updates still consult the checkpoint. Storage accounting retains its own inventory. Startup still finishes recovery before enabling capture. Overlay, log-path and focus guards stay in place.

The opt-in `benchmark_gallery_marker_reads` test uses `CLIPLINE_BENCH_LIBRARY`. On 171 local clips in a debug build, ten warm passes had median marker times of 181 ms uncached and 20 ms cached. The first cache fill took 222 ms. These timings exclude the UI and storage inventory. The live window Save then Stop test passed on AMD AMF H.264 with memory and disk replay. The blocked-save test matched immediate MP4 bytes after another 150 frames and recorder shutdown.

## Checkpoint (2026-12-16) Nightly 1.1.7 published

- [Nightly 1.1.7](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped December 16 at 11:43 PM Eastern (December 17, 04:43 UTC). It includes improved League cast and recast detection and recovery after chat closes (#421). Stable remains at 1.1.2.
- Both `nightly-v1.1.7` and the rolling tag pointed to `2a591a5b717e97d3259874d3c9835f427b89ab9d` (#422). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 49973779694](https://github.com/Clipline-CC/clipline/actions/runs/49973779694) passed after Dain approved signing. Both installation checks passed. All seven public downloads matched the signed build. Both installers passed Authenticode and timestamp checks. Both updater manifests verified and the signatures rejected altered bytes.
- WebView2 159.0.4402.55 is due for review January 15, 2027. All 45 frames of each Opus sample played in the staged runtime. The app probe enabled H.264 and AV1.

## Checkpoint (2026-12-16) Visual League chat guard

[Plan](docs/superpowers/plans/2026-12-16-league-visual-chat.md). For focused League combo capture, the recorder samples the existing video roughly eight times a second. A GPU thumbnail probe uses nonblocking D3D11 readback. Only a timestamp and the detector state reach the input sampler. The detector searches for the input bar and channel selector without OCR or saved snapshots.

Enter and slash still protect the gap between frames and serve as a fallback when the probe is unavailable. A detected input box pauses capture even if the opening key was missed. Two frames showing that the observed panel has disappeared can clear a stuck pause. An unrecognized layout alone cannot clear keyboard suppression. Pending inputs retain their original timestamps and may be omitted at a recording or replay boundary before the next check.

Local checks covered the K'Sante question at 0:31, later messages at 5:49 and 5:52, and the death recap. Try sending a question in Practice Tool, then cast Q. Move the chat panel and repeat. Older recordings with missing inputs cannot be restored by reanalysis.

## Checkpoint (2026-12-16) League chat submission

[Plan](docs/superpowers/plans/2026-12-16-league-chat-submit.md). The K'Sante recording has a gap in gameplay inputs from 0:30 to 5:58. The sampler stayed in chat suppression after the chat box disappeared. A held slash key could override Enter when sending a question. The recording cannot confirm exact key overlap. Slash now opens chat on the press edge, and Enter held across a focus change cannot clear suppression. Esc clears it explicitly.

The player harness displayed all 262 saved casts. Reanalysis cannot restore missing inputs. For a live check, submit a question while holding the slash key, release it, then cast Q and verify the strip. No recording or input data is included.

## Checkpoint (2026-12-16) Shared recast detection

[Plan](docs/superpowers/plans/2026-12-16-recast-windows.md). The shared tracker in `hud/recast.rs` handles gold, green, muted timer, projectile timer and hit-gated cues. Each profile defines its follow-up interval, input freshness and decode pre-roll. The ability editor exposes these rules. Lee Sin still uses energy and alternate artwork. Existing results remain available until **Update combos**.

- Vel'Koz Q uses a brief pale timer on launch. The full game went from 14 detections to 77 launches and 12 manual splits. Check 1:23.73 and 1:24.45. The short replay showed two launches and one split.
- Thresh Q starts cooling down on throw. A gold border on hit opens the follow-up window. The detector kept 37 throws and 10 follow-ups and dropped a false second Q at 8:01.27 during stun. Flay's cooldown typically appeared 0.54–0.59 seconds after input. Buffered raised E from 4 to 25 detections.
- Lissandra's 94 E events and all 235 events in 62 Rakan blocks matched the prior detector. Closely timed collisions and presses near automatic expiry remain ambiguous. These are HUD estimates.

## Checkpoint (2026-12-16) Lissandra E

[Plan](docs/superpowers/plans/2026-12-16-lissandra-e.md). The Lissandra E preset detects the muted claw and short countdown at launch. A fresh E input followed by an early cooldown can confirm a teleport. The detector also accepts a direct transition from a saturated ready claw to a full cooldown, as seen at 9:11. Both stages use the E tile. The profile key changes only for Lissandra. Choose **Update combos** on older recordings.

The 22-minute VOD had 204 E presses. A local replay of the detector reported 56 launches and 38 teleports, up from 33 total E detections. The other 184 events matched the saved results. Spot checks include 1:33 for both stages, 2:11 for expiry, 12:49 for a rejected late tap and 20:35 for back-to-back casts. The teleport window is conservative near expiry and has only been checked against one game.

## Checkpoint (2026-12-16) Vayne and summoner detection

[Plan](docs/superpowers/plans/2026-12-16-vayne-hud.md) on `fix/league-vayne-hud`. Tumble uses the existing Duration rule to detect its gold border at activation. The HUD detector can retain a calibrated layout for up to two seconds while health or mana and three dividers remain visible. D and F also recognize a partial blue cooldown with bright timer digits. Two consecutive frames and a matching input are still required. Detector version 3 leaves previous results available until the user chooses **Update combos**.

Replayed a shared 36-second Vayne export using the full session's input timings. At the estimated recording start of 29:24.10, the detector reported 12 Tumbles from 32 presses, R at 1.40s, E at 8.77s, Barrier at 13.25s and Flash at 15.57s. Q, R and Flash were consistent across seven nearby alignments. One missed Barrier. Verify against the original recording if available. The export has its old combo strip baked in.

Compared 399 selected 12-second blocks across 38 local recordings, including all blocks containing D or F presses. Detections rose from 1,538 to 1,549. There were 12 additions, 33 timing changes and one removal, a Rakan D press with 32 seconds still on cooldown. Workspace tests, Clippy with warnings denied and 33 Node tests passed. No recordings or marker files are included.

## Checkpoint (2026-12-15) Nightly 1.1.6 published

- [Nightly 1.1.6](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped December 15 at 10:07 PM Eastern (December 16, 03:07 UTC). It includes League combo sizing (#416), encoder timeout recovery and alerts (#417), and Cloud processing checks (#418). Stable remains at 1.1.2.
- Both `nightly-v1.1.6` and the rolling tag pointed to `454a672138d1936dadea3e960c909080e6271b35` (#419). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 49702838815](https://github.com/Clipline-CC/clipline/actions/runs/49702838815) passed after Dain approved signing. Both installer checks passed and all seven public assets matched the signed build. Both Authenticode signatures and timestamps verified. Both updater manifests verified and the signatures rejected altered bytes.
- The next WebView2 review is due January 14, 2027. The staged 159.0.4402.55 runtime played all 45 frames of each Opus sample. The app probe enabled H.264 and AV1.

## Checkpoint (2026-12-15) Live encoder timeout recovery

- Big Walk on Nightly 1.1.5 stopped recording twice after AMD H.264 MFT input timeouts. The same error was logged on 1.0.15 before VBR. Some shorter gaps coincided with high GPU 3D usage. The trigger for the long stalls remains unconfirmed.
- The recorder now finalizes completed footage, rebuilds the replay buffer and continues an active full session in a new file. One retry is followed by one attempt excluding the stalled encoder candidate. Stop and quota still take precedence. The user's encoder preference is unchanged.
- A dedicated `encoder-timeout` event bypasses the generic network timeout message. The in-app alert links to the encoder selector. When Clipline is in the background, Windows also receives a notification with the same recovery status and advice. Slow frames alone stay in diagnostics.
- Replay saves queued at timeout include output already collected by the encoder. Saves and bookmarks requested while the replacement starts are rejected so they cannot capture a different timeline. Explicit encoder fallback keeps the recovery advice and settings shortcut.
- On a repeat, compare `mft_slow_frame`, `mft_input_timeout`, `recorder_encoder_timeout` and `encoder_selected` in the local log. The UI label can stay the same when the API changes from MFT to FFmpeg. A hardware timeout under load still needs live validation.

## Checkpoint (2026-12-14) Nightly 1.1.5 published

- [Nightly 1.1.5](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped December 14 at 9:46 PM Eastern (December 15, 02:46 UTC). It includes the combo and viewer changes in #413. Stable remains at 1.1.2.
- Both `nightly-v1.1.5` and the rolling tag pointed to `d43f8387040449648172ff85309d9c630a3f8e25` (#414). GitHub reported a tag creation rule bypass on the normal version tag push.
- [Run 49444519948](https://github.com/Clipline-CC/clipline/actions/runs/49444519948) passed after Dain approved signing. Both installation checks passed. All seven public downloads matched the signed build. Both timestamped Authenticode signatures and updater manifests verified, and the updater signatures rejected altered bytes.
- WebView2 159.0.4402.55 was rechecked and remains due for review January 13, 2027. All three Opus samples played through the final frame in the isolated runtime. The app probe enabled H.264 and AV1.

## Checkpoint (2026-12-15) Cloud upload processing

- A Big Walk trim finished processing after the desktop's 30 readiness checks. The desktop now shows “Uploaded — processing” and keeps the remote ID and local file.
- A single native task checks pending transfers at launch and after upload or reconnect. It uses read-only status requests, backs off to five minutes, and sleeps when idle. It recognizes the old timeout message and skips unrelated errors. A confirmed failure enables retry.
- After sign-out, a server and user fingerprint protects retained uploads on reconnect. Changing audio on retry replaces the prior attempt for that path. Temporary readiness errors continue in the background. Permission errors stop automatic checks.
- When sign-out interrupts tracking before Cloud returns an ID, reconnect enables manual retry. The upload dialog advises checking Cloud first because the original transfer may have completed.
- The gallery and viewer enable sharing only for ready, shareable clips. Late completion offers Copy link without overwriting the clipboard, reapplying visibility or deleting the local clip.

## Checkpoint (2026-12-14) Opt-in combo updates

- The viewer's **Combo** checkbox controls both playback and burn-in for **Create clip** in Trim. Unchecked trims keep editable inputs. Ranges without detected casts skip rendering. Play exports stay unchanged.
- Review shows **Update combos** next to Combo when a local clip has older detector results. Gallery scans, seeking and burn-in reuse the saved casts. Gaps in a partial older analysis stay empty until the user updates it.
- The worker refreshes just the requested clip, observes the usual recording pauses and speed limits, and replaces the saved file only after every block succeeds. A failed or interrupted refresh leaves the previous analysis available.
- New checkpoints separate the recording, champion and input fingerprint from detector rules. Keep the legacy keys in `league_combo/hud/rules.rs` frozen for Nightlies 1.1.1 through 1.1.4. Bump `VERSION` in `library/casts.rs` for detector changes that should offer an update.

## Checkpoint (2026-12-14) Nightly 1.1.4 published

- [Nightly 1.1.4](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 22:11 UTC.
  Both `nightly-v1.1.4` and the rolling tag pointed to `8d204ef4e86c540275c49fad32f5737f4ce2d288`
  (#411). GitHub reported a tag creation rule bypass on the normal version tag push.
- Includes variable bitrate recording (#405), League HUD fixes (#410) and FPS-aware Basic presets,
  replay estimates and disk buffer controls (#409). Stable remains 1.1.2.
- [Run 49399209776](https://github.com/Clipline-CC/clipline/actions/runs/49399209776) passed after Dain approved signing.
  Both installation checks passed and all seven public downloads matched the signed build.
  Both timestamped Authenticode signatures and updater manifests verified. Updater signatures rejected altered bytes.
- WebView2 159.0.4402.55 is due for review January 13, 2027. All three Opus samples played to
  completion in the isolated runtime. The app probe enabled H.264 and AV1 only.

## Checkpoint (2026-12-14) Variable bitrate recording, filler-NAL stripping, and longer GOPs

- **Default quality-targeted VBR (`video_rate_control`):** Added `VideoRateControl` (`Variable` default, `Constant` opt-in) persisted on `AppSettings`, exposed as **Bitrate mode** in **Settings → Recording** (applies to both Basic and Advanced modes), and logged in support diagnostics. Existing settings files without `video_rate_control` upgrade seamlessly to `Variable`.
- **Encoder wiring (`clipline-capture`):**
  - Added neutral `RateControl::{Variable { quality, max_bitrate_bps }, Constant { bitrate_bps }}`.
  - **Media Foundation (`MftH264Encoder`, `SoftwareMftH264Encoder`):** `Variable` configures `eAVEncCommonRateControlMode_Quality (3)` + `CODECAPI_AVEncCommonQuality` (`Compact=35`, `Balanced=50`, `Sharp=68`, `Maximum=85`; Advanced interpolates from bitrate + output dimensions) + `CODECAPI_AVEncCommonMaxBitRate` before `SetOutputType`, without forcing `MF_LOW_LATENCY`. `Constant` retains strict CBR + `MF_LOW_LATENCY = 1`.
  - **FFmpeg (`ffmpeg_encoder/args.rs`):** Added `backend_rate_control_for` keeping `backend_rate_control` (CBR) intact for share/combo exports. `Variable` maps AMF (`-rc qvbr -qvbr_quality_level`, higher = sharper, empirically calibrated on RX 6700 XT), NVENC (`-rc vbr -cq -b:v 0 -maxrate -tune hq`), QuickSync (`-global_quality -low_power 0`), SVT-AV1 (`-crf -preset 8`), and MF software (`-hw_encoding 0 -rate_control quality -quality`).
- **Filler-NAL stripping & longer GOPs:**
  - `annexb::h264_access_unit` and `annexb::annexb_to_avcc` now drop H.264 Filler Data NAL units (type `12`), matching HEVC (`hevc.rs`).
  - Lengthened GOP from 0.5 s to **1 s** for replays (`replay_gop_frames`) and **2 s** for full sessions (`full_session_gop_frames`).
- **Plan:** `docs/superpowers/plans/2026-12-14-variable-bitrate-recording.md`.

## Checkpoint (2026-12-13) Nightly 1.1.3 published

- [Nightly 1.1.3](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped at 23:45 UTC.
  Both `nightly-v1.1.3` and the rolling tag pointed to `70e19124f06d551fa8ba175458bee82adb05a01d`
  (#402). GitHub reported a tag creation rule bypass on the normal version tag push.
- Includes the first-run save fix (#396) and League ability rules (#401). Stable remains 1.1.2.
- [Run 49177792460](https://github.com/Clipline-CC/clipline/actions/runs/49177792460) passed after Dain approved signing.
  Both installer checks passed. All seven public files and both updater manifests matched the signed build.
  Both timestamped Authenticode signatures verified. Updater signatures passed and rejected modified bytes.
- WebView2 159.0.4402.55 remains due for review January 12. H.264, AV1 and HEVC samples with Opus
  played to completion in the isolated runtime. Clipline's probe enabled H.264 and AV1 only.

## Checkpoint (2026-12-13) League ability rules

- Manual charges nominate one candidate on key-up before the configured deadline. Pyke Q and Xerath Q use 3s,
  Pantheon Q, Poppy R and Varus Q use 4s, Vi Q uses an experimental 4.25s and Zac E uses 4.5s.
  A fresh blue cooldown must still confirm the candidate. Ignore repeat flashes within 600ms per manual slot,
  including pre-roll. Older clips lack release timing and retain the short matching window.
  The HUD review covered Vi, Varus, Pyke, Poppy (one cast) and Zac. With simulated releases, adding ten taps
  per candidate left the same 376 detections across ten recordings and suppressed seven extra Varus flashes.
  These were reconstructed inputs. Validate timeout and interruption handling on new recordings.
- Viego W uses standard press timing because the recorder cannot distinguish possession. This preserves borrowed
  instant casts but can miss Spectral Maw when the hold exceeds the half-second matching window.
- Galio W uses experimental `AutoCharge2`. A tracked gold border ending after a hold timestamps release.
  Short taps can go straight to cooldown. Verify the border and interrupted casts in a fresh Galio recording.
  Playback gets the candidate lookback from the same roster as background analysis and burn-in.
- With the local `target/league-wiki/league-ability-data.json` snapshot, run `node scripts/league-ability-editor.cjs --review`
  to generate `target/league-ability-review.html` and `target/league-wiki/ability-review.{csv,json}`.
  Snapshot champion and slot identities must match the roster. Assignment edits can reuse the same evidence.
  These local files are untracked and a full Cargo clean removes them.
  The review worksheet keeps its own draft, preserves existing rules and prefills only high-confidence suggestions.
  Family labels describe mechanics. Verify HUD behavior in footage before promoting a suggestion, especially for charges
  that cancel on timeout but still go on cooldown. Run `node --test scripts/classify-league-abilities.test.cjs` for the classifier.
- Run `node scripts/league-ability-editor.cjs` and open `target/league-ability-editor.html` for the offline Q/W/E/R worksheet.
  Export the full CSV before regenerating the page. Import restores a draft. The editor never changes a running recorder.
- Review the exported diff against `apps/clipline-app/league-abilities.csv`, replace that file and rebuild to apply assignments.
  Blank slots use Standard. The 173 rows cover 176 spell keys via Wukong, Nunu and Renata aliases.
  Preserve tuned variants unless a recording supports a change. Lee Sin recasts and Mega Gnar retain their own artwork.
- Preview, background analysis and export resolve the same per-slot rules. The four effective rules fingerprint each checkpoint.
  Existing all-Standard checkpoints stay valid. Old champion-specific profiles reanalyze once.
- Local replay comparison matched 1,765 casts across 656 blocks in 16 clips, including the post-1.1.1 Blitzcrank and Braum fixes.
  Generic gold recasts, dim-to-cooldown delays and form swaps have synthetic coverage. Check new assignments against actual footage.

## Checkpoint (2026-12-13) Stable hotfix 1.1.2 published

- [Stable 1.1.2](https://github.com/Clipline-CC/clipline/releases/tag/v1.1.2) became GitHub's latest release at 21:17 UTC.
  Tag `v1.1.2` points to `dccf1c01ab1db1e566b16f9f1116cf110b49baad` on main (#399).
  GitHub reported a tag creation rule bypass on the normal push. No forced update or rule change was needed.
- #397 fixed the first-run save failure on Stable. Users stuck in setup need to run the installer manually.
  #396 brought the same fix to develop. The rolling Nightly stays on 1.1.1 at `1617601e` and still has the bug.
  Choose 1.1.3 or higher for the next Nightly. League combo support and dependency upgrades stayed on develop.
- [Stable run 49158420270](https://github.com/Clipline-CC/clipline/actions/runs/49158420270) passed after Dain approved signing.
  Both install checks passed. All seven asset hashes and both public updater manifests matched the staged release.
  Both timestamped Authenticode signatures and updater signatures verified. Altered data failed verification.
- Use the [Stable hotfix runbook](docs/release-updates.md#stable-hotfixes) for future targeted fixes.
  This merge carries the release version, WebView2 review dates and process into develop while preserving its dependency versions.

## Checkpoint (2026-12-12) Nightly 1.1.1 published

- [Nightly 1.1.1](https://github.com/Clipline-CC/clipline/releases/tag/nightly) shipped the League combo strip (#393) after release preparation in #394.
  Both `nightly-v1.1.1` and `nightly` pointed to `1617601e349f17bbf4bde3887cbcbf3ec6a65a30` at publication. Stable stayed on `v1.1.0`.
  GitHub reported a creation-rule bypass on the normal version-tag push. No tag was forced or rules changed.
- [Nightly run 49049909380](https://github.com/Clipline-CC/clipline/actions/runs/49049909380) passed. Dain approved signing after review of the unsigned archive, versions, notes and runtime hashes.
  Both Windows installation checks passed, including worker and uninstaller checks. All seven public downloads matched the staged files.
  Independent checks confirmed SHA-256 hashes, timestamped Authenticode signatures and both updater manifests and signatures. Modified installer bytes failed verification.
- Fixed WebView2 `159.0.4402.55` passed ACL checks and isolated playback tests for H.264, HEVC and AV1 with Opus. Review renewed through 2027-01-11.
  The local MFT event-pump timing test failed once, then passed in isolation and in the full workspace rerun. Clippy passed.
- The release page now compares `nightly-v1.1.0...nightly-v1.1.1`. Generated notes and feeds still reference the rolling tag, which moved during publication.
  Use the previous immutable version tag when generating the next Nightly comparison.

## Checkpoint (2026-12-12) League combo strip

- **League of Legends → Combo** configures combo input recording (defaults on, preserving saved opt-outs), display corner (`bottom_left` default), combo size (50%, 75%, 100% default, 125%), and optional per-action binding overrides (validated in Rust on save). Playback and new trims use the saved size without reanalyzing clips.
- `clipline-lol::bindings` loads the newest valid `Config/PersistedSettings.json` or `Config/input.ini` (global + champion sections + manual overrides), and `league_combo.rs` + `windows/league_combo.rs` sample only resolved ability/summoner/usable-item/trinket controls at 4 ms while League has focus (best-effort chat filter, no attacks). Practice Tool dummy error objects on `items` deserialize as empty.
- `league_combo/hud.rs` detects confirmed casts locally from the bottom HUD rail and cooldown transitions, including champion profiles for Neeko, Lee Sin (Q/W/E recasts + energy spend), Rakan (Q launch/heal, E dashes, R border), Kai'Sa (E buff + delayed confirm), Twitch (Q dim/camo), Gnar (Mega form + Wallop ordering), and Viktor (E aim lookback, R storm border). Scoped CommunityDragon allowlist in `image_proxy.rs` permits only the 6 Mega Gnar / Lee Sin recast sprites.
- `library/casts.rs` provides on-demand preview, trim analysis, RAM cache, versioned atomic checkpoints in `%LOCALAPPDATA%/Clipline/combo-analysis` (bump `VERSION` when detection changes), and a background worker queue with priority preemption, active-game/full-session pausing, and title-bar progress.
- `ui/league-combo.js` + `ui/league-spells.js` render up to 6 media-time animated icons in any corner. Trim exports with **Combo** enabled use `combo_frames.rs` (sparse APNG matching the 140 ms rise / 280 ms fade) + `library/combo_export.rs` (verified FFmpeg, copied audio, rollback on error).
- Verify with `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `node --test apps/clipline-app/tests/league_combo.test.cjs`, and (on Windows with `CLIPLINE_TEST_LEAGUE_VIDEO`) `cargo test -p clipline-app --bin clipline-app benchmark_local_combo -- --ignored --nocapture`.

## Checkpoint (2026-12-11) Stable and Nightly 1.1.0 published

- [Stable 1.1.0](https://github.com/Clipline-CC/clipline/releases/tag/v1.1.0) became
  GitHub latest at 01:00 UTC on December 12. [Nightly 1.1.0](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
  followed at 01:01 UTC. Both were December 11 local time. Tags `v1.1.0`,
  `nightly-v1.1.0` and the rolling `nightly` pointed to
  `d8584f0115c6b9bdb0e18ac545dc4199ca366a0f` (PR #390) at publication.
- [Stable run 48906374361](https://github.com/Clipline-CC/clipline/actions/runs/48906374361)
  and [Nightly run 48906373070](https://github.com/Clipline-CC/clipline/actions/runs/48906373070)
  passed. Dain approved both signing jobs after review of the unsigned archives,
  pinned runtimes and generated notes. All four clean Windows installs passed.
  Both workflows verified their public downloads against staged bytes.
- All fourteen downloaded assets matched their SHA-256 digests. Each installer had
  valid timestamped Authenticode and updater signatures. A one-byte change invalidated
  each updater signature. All four feeds named the expected installer variant.
  Both Stable latest endpoints matched the versioned manifests.
- Both jobs generated notes. On the Nightly release page the comparison now starts
  at `nightly-v1.0.20`. The verified Markdown asset and feeds retain the generated
  rolling comparison. Use the previous immutable tag in future Nightly links.
- Staged WebView2 x64 159.0.4402.55 passed both app-package access checks on 275
  entries. H.264/Opus, HEVC and AV1 played through the end in an isolated host.
  [Runtime 159 guidance](https://learn.microsoft.com/en-us/microsoft-edge/webview2/release-notes/runtime/159)
  covers Windows 11 too. The installer still logs and continues if the Windows 11
  grant fails. Smart App Control On and in-place upgrades remain untested.
- Subsequent develop changes include the toolchain action (#386) and serde and
  sha2 updates (#391). The Boa GC update (#387) needs a matching engine update.

## Checkpoint (2026-12-11) Signed Nightly 1.0.20 published

- [Nightly 1.0.20](https://github.com/Clipline-CC/clipline/releases/tag/nightly) went live
  at 23:27 UTC. Both `nightly-v1.0.20` and the rolling `nightly` tag pointed to
  `62d3c4c870adc4f4318ca5c3e01c0e65e8e33867` (PR #381) at publication.
- PR #380 protects clips in fallback folders, rechecks reconnected drives, preserves
  compilations on failed ungroup, checks CS2 configuration against the confirmed preview,
  and keeps failed audio preference saves from silently changing exports.
- [Release run 48893512459](https://github.com/Clipline-CC/clipline/actions/runs/48893512459)
  passed. The unsigned archive digest and pinned WebView2 and FFmpeg files matched.
  Dain approved signing. Both clean Windows installs passed, including the application,
  plugin worker and uninstaller. The workflow verified the published bytes.
- Independently downloaded all seven assets and matched their SHA-256 digests. Both
  installers had valid timestamped Authenticode signatures. Both feeds selected the
  correct variant. Each updater signature verified with the committed public key and
  failed after a one-byte change in memory.
- H.264/Opus and AV1 played through the end in an isolated host with the standalone
  WebView2 159.0.4402.55 runtime and app probes. HEVC stayed disabled. Review due
  2027-01-10. Smart App Control On and an in-place Stable upgrade still need testing.
- GitHub returned HTTP 403 for optional release-note generation. The workflow used
  the generic fallback text. An existing Windows MFT event pump shutdown assertion
  failed once locally, then passed 20 isolated runs, full workspace reruns and CI.

## Checkpoint (2026-12-11) Signed Nightly 1.0.19 published

- [Nightly 1.0.19](https://github.com/Clipline-CC/clipline/releases/tag/nightly) went live
  at 21:53 UTC. Both `nightly-v1.0.19` and the rolling `nightly` tag pointed to
  `167037d8e0843b4af55c719099a6a8459486bf4b` (PR #378) at publication.
- [Release run 48877968838, attempt 2](https://github.com/Clipline-CC/clipline/actions/runs/48877968838/attempts/2)
  reused the successful checks and unsigned build after the first attempt was cancelled
  before signing. Dain approved the retry on the same tag. Authenticode signing, Tauri
  updater signing, both clean Windows install checks and public byte verification passed.
  Each install check verified the app, plugin worker and uninstaller.
- All seven public downloads matched their SHA-256 digests. Both updater manifests pointed
  to the correct 1.0.19 variants. Each embedded signature verified the downloaded installer
  against the committed public key and rejected a one-byte change. The public installers,
  extracted apps and workers, and all eight standalone FFmpeg binaries passed signature checks.
- The standalone WebView2 159.0.4402.55 runtime played H.264/Opus through the end in an
  isolated host. The app's probes enabled H.264 and AV1 on the test machine. HEVC stayed
  disabled even though the sample played. WebView2 review is due 2027-01-10.
- GitHub denied the read-only build's release-note generation request (HTTP 403).
  The release page notes the pending Smart App Control test. The workflow-generated
  Markdown asset and updater feeds retain the generic fallback text.

## Checkpoint (2026-12-11) Windows signing and managed FFmpeg migration

- [FFmpeg runtime 1](https://github.com/Clipline-CC/clipline/releases/tag/ffmpeg-runtime-1)
  re-signs the pinned BtbN build. All eight PE signatures and public asset digests were checked.
  Keep this prerelease available for both installer variants.
- Nightly and Stable now compile on clean runners, bundle and sign in `release-signing`,
  then install and verify each variant on separate Windows runners before publishing.
  See [release operations](docs/release-updates.md) for approval, OIDC and renewal details.
- The 1.0.18 managed runtime can run until replacement. Startup skips other winning candidates
  and waits for FFmpeg processes before swapping. After three automatic attempts per older
  manifest, use Settings > Optional FFmpeg component > Install / Repair. A temporary-directory
  migration with the actual 1.0.18 and signed archives passed on Windows.
- **Acceptance pending.** No clean Windows 11 VM with Smart App Control On is available.
  Resume [task 7](docs/superpowers/plans/2026-12-11-authenticode-signing.md) for both installers,
  the working and blocked upgrade paths, playback, posters, export and FFmpeg recording.
  Signature checks alone do not establish compatibility with every Windows policy.

## Checkpoint (2026-12-10): Nightly `1.0.18` Published (`nightly-v1.0.18`); `1.0.17` failed

- **Nightly `1.0.17` never published.** Its release `checks` job ([run 48485779818](https://github.com/Clipline-CC/clipline/actions/runs/48485779818)) failed seven log-tail tests with "Log file resolved outside the confirmed path". On the Blacksmith runner the temp path is an alias, and `open_verified` compared the handle's final path with the raw confirmed path. Sign and publish never ran, and the leftover build was cancelled. The `nightly-v1.0.17` tag stays at `5e46c5bc` and was not reused.
- **Fix (PR #369):** `log_tail::unaliased_path` expands 8.3 short names with `GetLongPathNameW`, which substitutes entry names only and never link targets. It resolves only the drive root, so `subst` and mapped drives map to their targets. Two Devin findings were fixed in the same PR:
  - Re-canonicalizing the whole path at open time would follow a parent directory swapped for a junction mid-open, so the full path is no longer re-resolved.
  - `GetLongPathNameW` rejects paths past `MAX_PATH` without the long-path opt-in, so `windows::long_path_name` first rebuilds the path in `\\?\` form from its components.
  - Tests cover the junction, a path past `MAX_PATH`, the 8.3 expansion, and the `\\?\` rebuild. A `subst` drive was checked locally with a temporary probe.
- **Published Nightly `1.0.18`:**
  - **Release commit:** `61aa5b1406494ffe8075d093d8ba3928251d4a75` on `develop` (PR #369)
  - **Immutable tag:** `nightly-v1.0.18`
  - **Rolling release:** https://github.com/Clipline-CC/clipline/releases/tag/nightly (published `2026-12-10T07:05:39Z`, prerelease, `targetCommitish` = the release commit)
  - **Workflow:** **Nightly Release** ([run 48490548322](https://github.com/Clipline-CC/clipline/actions/runs/48490548322)) passed `checks`, `build`, `sign` (after `release-signing` approval), and `publish`, including `Verify public release bytes`.
  - **Assets (exactly 7):**
    - `Clipline_1.0.18_x64-setup.exe` (13,230,409 B) and its `.sig`
    - `Clipline_1.0.18_x64-standalone-setup.exe` (384,394,455 B) and its `.sig`
    - `latest.json` and `latest-standalone.json` (`1.0.18`, signed)
    - `release-notes-1.0.18.md`
  - **Content since `1.0.16`:**
    - Flexible plugin platform P1a–P3.0 (PRs #362–#366)
    - UI critique fixes (PR #367)
    - The log-tail alias fix
  - **WebView2:** the pin stays at `158.0.4370.61`, reviewed `2026-12-10`, next review due `2027-01-09`.
- **Next Stable note (unchanged):** reconcile `main` (`17b2c14d`, one commit ahead of `develop`) before fast-forwarding it.

## Checkpoint (2026-12-09) — UI critique fixes, post-Slice-4 review rounds (`feat/ui-critique-fixes`)

Neon reviewed the branch after Slice 4; two fix rounds and two follow-ups landed. Nothing is pushed or PR'd yet.

- **Rust/delete round:** a Recycle Bin refusal now becomes an explicit **Delete permanently**; **Undo** restores the mp4 first; `add_to_group` is junction-safe; GC and Undo folder protection; unlisted defaults.
- **UI round:** date-bucket ranks, Trim/metadata framing, a `t_s` guard on marker ticks, menus own their keys and clean up with the clip (and stay inside the window), bulk selection is scoped to the matches and pruned when filters hide it, and dialog errors show inline in the dialog (the bulk upload dialog is styled; Escape cancels an inline rename; pointer dismissals keep focus).
- **Count units:** the header counts **clips** (group members individually, `GalleryWindowCore.countLocalClips`; same number as the rail), the page window counts **cards** (a group is one). The pagination bar now reads only "Page N of M"; `GalleryWindowCore.pageLabel(info, unit)` puts the range and its unit ("Showing cards 1–60 of 115 · a group is one card"; Cloud says "clips") in the tooltip and the nav's `aria-label`. The header count's tooltip names clips.
- **Session trims:** a trim of a League session fell back to the date title because `summary_for_full_session` only matched `kind === "session"`. Trims named `session_*_trim_*` now title like their source ("Ezreal · 12/9/11"; trims of replays keep the replay's clip title). A preview that equals the date fallback now counts as `date` in `GalleryCardCore.cardTitle`, so line 2 no longer repeats the time. No date-stamp title is ever written to a sidecar (`title` is only set by a user rename), so no source-side change was needed; user-renamed titles still win.
- **Dain's hands-on pass (real app, real library):** the search focus ring now outlines the whole field, not the borderless inner input. The changed-setting highlight is evenly inset: it sits on an always-present `::before` that only toggles opacity, so it stays paint-only per the `3cc72be8` perf guard. The rail buffer state is one short word ("Live" / "Waiting" / "Off" / "Disk full") with the full phrase in the tooltip, the `aria-label` and a `.sr-only` prefix. Toasts float over the content instead of taking a grid row; `appStatusPlacement()` in `feedback.js` anchors them above the gallery pagination, under the review header, or in the settings gutter. Dain signed off on the look.
- **Decided:** the active rail game icon keeps its pulsing amber glow (ignored as `dark-glow` in `.impeccable/config.json`); Discard Changes staying two-step is intentional.
- **Startup-restart stall (`ec0a2350`):** the "flaky" `a_full_session_resized_during_startup_is_replaced_at_the_new_size` was a real stall. `discard_full_session_recording` cleaned the session folder under the process-wide `gc::lock_clip_mutations()` on the recorder thread; another holder (in the test binary, a parallel test; in the app, a Recycle Bin delete or quota GC) blocked the restart for ~4 s, so the test's fixed 8 s Stop reached a replacement run with no footage. The recording is still deleted synchronously (recovery would otherwise publish it after a crash); only the folder cleanup runs on a background thread (`cleanup_discarded_startup_session`; launch recovery sweeps any folder it misses). The resize device tests now stop once the restarted run reports ≥2 segments. 3/10 full-binary runs failed before, 0/6 after. Remaining clip-lock touchpoints on the recording loop are rarer and predate this branch: failed-save folder cleanup and full-session quota auto-delete. Note `delete_clips`/`undo_delete` hold the lock across Recycle Bin shell calls.
- **PR #367 review (Devin, 5 findings, all fixed and threads resolved):**
  - `2111bcae`: permanent delete of a refused group member removes the member first, then recycles its compilations instead of unlinking them; one the bin refuses is kept and reported.
  - `2111bcae`: a folder's `clipline-session.json` is recycled with its last clip (`clipline_storage::take_emptied_session_meta`, under the session lock). Undo restores it beside the clips it brought back and keeps a fresh copy a save wrote meanwhile.
  - `c6dd964e`: uploads fall back to the clip's saved Review audio selection when a request has none (`upload_audio_track_ids`). Every upload carries a required `expectedAccount`; the backend refuses a mismatch, and a bulk batch stops when the account changes.
  - `38975a44`: wheel over the marker list scrolls it instead of zooming the timeline.
- **Marker stacks (`634e569d`, Dain's call):** clicking a stack plays from its first event, like a single marker. Hovering it lists the events (120 ms open delay, 250 ms close grace, no focus steal). Down or Up opens the list from the keyboard; a touch tap lists the events instead of playing. Escape on a hovered list leaves focus where it was. Verified in the live app on a session whose stack spans 2:12–2:27.
- **Second review round (`9ca40cd8`, `68c6c6ce`):** bulk upload sends no audio selection, so untouched clips upload as-is instead of being remuxed. **Follow-up (predates this PR):** the `clipline-mp4` remux drops composition offsets (`ctts`), so a saved audio selection on an imported B-frame MP4 still loses presentation timing. Preserve the offsets, or reject such files before publishing.
- **Separate flake seen once:** `bh02_failed_export_preserves_existing_clip_and_orphan_sidecars` failed with `mp4 trim io: Access is denied (os error 5)` in 1 of ~15 full-binary runs — likely Defender/indexer touching a just-written temp file; not investigated.
- **Known environment-only test failures on this dev machine** (not code regressions): the clipboard test `bh10_file_copy…` fails with access denied (also fails on `develop`), and two WGC live-frame tests need the primary monitor. Everything else in `cargo test --workspace --no-fail-fast` is green; clean-cache clippy is clean. After `ec0a2350`, a full `cargo test --workspace` passed with nothing failing (those environment tests included).

## Checkpoint (2026-12-09) — UI critique fixes, Slice 4 (Settings, first-run, type floor)

- **Settings shell:** fixed height (`min(720px, 100%)` of the page) so the tab bar and footer never move; body scrolls and resets on tab change. Nine tabs became six — **General** (+ first-time wizard), **Capture** (+ Hotkeys), **Recording**, **Games**, **Storage & cloud**, **Support**. `openCloudSettings()` opens Storage & cloud and scrolls to `#settings-group-cloud`; plugin-declared Games tabs live in their own dialog and are unaffected.
- **Type floor:** labels/meta are at least 11px (rail, card sub-line/duration/kind badge, CS2 stat labels, marker sublabels), ruler ticks 10px, first-run hints 12px. The marker-cluster count glyph stays 10px. The rail is still 64px.
- **First-run / copy:** descriptions wrap (the global `label span { white-space: nowrap }` clipped the quota text); "Set region" and the lowercase placeholders are sentence case; the discard warning uses an icon + weight instead of a red glow; changed-state blur glows became rings.
- **Review @ 960×640:** the events strip is one row tall and content-sized, the transport tightens to one row at a small picture (picture 431→566px wide; 360→495px in Trim). Space/Enter on a focused control (`PlayerCore.keyDefersToFocusedControl`) no longer toggles playback.
- **Cards:** a date-titled card ("Dec 9 · 4:01 PM") no longer repeats the clock time on line 2 (`GalleryCardCore.leadLabel`).
- **Verified:** `cargo test --workspace` is green except three native device tests that depend on the desktop session here (`bh10_file_copy…` clipboard access denied; two WGC live-frame tests) — they passed earlier on this branch and no Rust changed; clean-cache clippy is clean.

## Checkpoint (2026-12-08) — Flexible Plugin Platform Milestone P2

- **P2.1–P2.2** landed in `ed954337` with typed telemetry manifests, permission reapproval for connector changes, and source watermarks for save fences.
- **P2.3** adds the shared loopback HTTP listener and the host-owned **Connection** tab. A Dota 2 GSI fixture sends real HTTP requests through the worker and verifies the resulting clip sidecar. CS2 retains its dedicated listener and setup workflow.
- **P2.4** adds explicit confirmation in the host-owned **Log Source** tab, share-delete rotation, prefix filtering, credential redaction, and bounded UTF-8 line batches. The tailer reports EOF to the save fence and shows a diagnostic for UTF-16 input.
- The SDK documents both connector manifests, reserved tabs, and how observations reach saves. [Plugin SDK](sdk/plugin-sdk/README.md)
- **Verified** on Windows with `CI=1` (2,459 passed, 6 ignored) and clean-cache workspace Clippy (zero warnings). The Linux workspace check covered all targets in WSL. All six external CS2 goldens matched and passed respawn continuity at five-event intervals, or three-event intervals for the four-event fixtures.

## Checkpoint (2026-12-08) — Flexible Plugin Platform Milestone P1 (P1.1–P1.6)

- **P1.1–P1.3** landed in PR #362. GSI stamps millisecond wall time at ingress, marker upserts preserve omitted fields across retained matches, and additive v1 sidecar data survives P1 trims and budget fitting.
- **P1.4** adds bounded shared image dictionaries to clip sidecars. Review resolves images under the producer's policy, uses cached artwork after uninstall, and falls back to glyphs when artwork is missing.
- **P1.5** centralizes CS2 telemetry checks, pins reserved game keys and Settings tabs, and validates `min_clipline_version` during loading and GitHub staging. Permission snapshots still store telemetry as a string.
- **P1.6** updates the [plugin SDK](sdk/plugin-sdk/README.md) and its wire contract tests. The [P1 plan](docs/superpowers/plans/2026-12-08-flexible-plugin-platform.md) tracks the six slices.
- **Verified** on Windows with `CI=1` (2,425 passed, 6 ignored) and clean-cache workspace Clippy. The touched crates also passed a Linux-target check. All six external CS2 goldens matched and passed respawn continuity at five-event intervals, or three-event intervals for the four-event fixtures.

## Checkpoint (2026-12-07): Nightly `1.0.16` Published (`nightly-v1.0.16`)

- **Published Nightly `1.0.16`:**
  - **Release commit:** `1f6ac9fed5fd80ce56df826f721825c73fb19104` on `develop` (PR #358)
  - **Immutable tag:** `nightly-v1.0.16`
  - **Rolling release URL:** https://github.com/Clipline-CC/clipline/releases/tag/nightly (`publishedAt: 2026-12-08T03:45:14Z`, `isDraft: false`, `isPrerelease: true`, `targetCommitish: 1f6ac9fed5fd80ce56df826f721825c73fb19104`)
  - **Workflows:** Blacksmith dry-run **Windows Nightly Benchmark** ([run 47939440887](https://github.com/Clipline-CC/clipline/actions/runs/47939440887)) passed end-to-end; **Nightly Release** ([run 47944468388](https://github.com/Clipline-CC/clipline/actions/runs/47944468388)) passed `checks`, `build`, `sign` (after `release-signing` approval), and `publish` including `Verify public release bytes`.
  - **Verified rolling assets (exact 7 assets):** `Clipline_1.0.16_x64-setup.exe` (`12,779,197` B / `12.19 MiB`) + `.sig`, `Clipline_1.0.16_x64-standalone-setup.exe` (`384,274,201` B / `366.47 MiB`) + `.sig`, `latest.json` (`1.0.16`, signed), `latest-standalone.json` (`1.0.16`, signed), and `release-notes-1.0.16.md`.
  - **Runtime & security updates:** Bumped Microsoft WebView2 Fixed Version runtime from `158.0.4370.45` to `158.0.4370.61` x64 (Dec 3 Chromium security update; reviewed `2026-12-07`, next review due `2027-01-06`; standalone smoke-tested locally for H.264/Opus playback, codec probes, `clipline-plugin-host.exe` packaging, and `clipline-img` rendering). Updated `serde_json` `1.0.150` → `1.0.157` in `Cargo.lock` for `RUSTSEC-2026-0649` and `RUSTSEC-2026-0650`.
  - **Release ordering & next Stable note:** The earlier M1-first Stable gate was explicitly waived for Nightly `1.0.16` (PR #355 removed bundled CS2, Developer Mode defaults to off, and Tauri's updater does not downgrade). Before cutting the next Stable release, reconcile `main` (`17b2c14d`, 1 commit ahead of `develop`) before fast-forwarding `main`.

## Checkpoint (2026-12-07): External CS2 Plugin Extraction & Developer Mode GitHub Installer (PRs #355–#357, merged to `develop`)

- **Approved plan:** `docs/superpowers/plans/2026-12-07-external-cs2-github-plugin-install.md` (Fable 5.2-reviewed; Step 0 published, Slices 1–2 merged to `develop` via PRs #355 and #356; Slice 3 finishes transactional GitHub Tauri commands, Developer Mode GitHub UI, and live end-to-end testing).
- **Step 0 — Standalone CS2 Plugin Repo (`https://github.com/Clipline-CC/clipline-plugin-cs2`, Release `v1.0.1`):**
  - Extracted CS2 plugin (`clipline-plugin.json` with `id: "clipline_cs2"`, `game_key: "cs2"`, `transform.js`, `assets/icon.png`, all 6 UTF-8-no-BOM `.jsonl` fixtures + `--golden` outputs, GitHub Actions CI running `clipline-plugin-test`, MIT + Apache-2.0 licenses) into `C:\Users\dain\Projects\clipline-plugin-cs2` and published public release `v1.0.1` (omitting custom `settings_tabs` so Clipline auto-generates `defaultGeneralSettingsTab` + host-injected CS2 **Setup** tab).
- **Slice 1 (PR #355, `adc5f02f`) — Remove Bundled CS2, Host-Own Setup Tab, Device-Name ID Rejection, & Multi-Worker Registry:**
  - Deleted `apps/clipline-app/plugin-seeds/cs2/` and `override_bundled_cs2` across settings/backend/UI; kept a frozen test-only CS2 fixture under `crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/`.
  - Hardened `clipline_plugin_protocol::ids::validate_plugin_id` to reject Windows reserved device names (`con`, `prn`, `aux`, `nul`, `com1`..`com9`, `lpt1`..`lpt9`), and added §6a to `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md`.
  - Made `host_cs2_gsi_setup_tab()` host-owned in `game_plugins.rs` (injected for any non-first-party worker claiming `cs2.exe`), generalized `GameRegistry::build_with_workers` with per-plugin conflict filtering and native-executable pre-seeding, and added host-owned `#cs2-orphaned-cfg-banner` in Settings -> Games so users can remove a previously installed Steam `.cfg` even with no CS2 plugin registered.
- **Slice 2 (PR #356, `cf389eeb`) — Hardened GitHub Fetcher, Allowlist Zip Extractor, Versioned Storage, & Per-Plugin `DevPluginManager`:**
  - Added `apps/clipline-app/src/github_plugins.rs`: strict `parse_github_repo_url`, 14-variant `GithubPluginError`, `Policy::none()` + `no_proxy()` + `User-Agent: Clipline` + max-3-hop manual redirects restricted to `api.github.com` and `codeload.github.com`, `/releases/latest` -> `/commits/{tag}` (404 fallback to `default_branch`, 409 `EmptyRepository`) -> 40-hex commit SHA -> `codeload` zipball capped at 10 MiB, in-memory manifest-allowlisted `zip` 9 extractor (4096-entry cap, duplicate/symlink/traversal/LFS-pointer rejection, PNG/WebP validation, domain-separated `content_sha256`), reparse-verified `plugins/<producer_id>/<sha12>/` writer, and `<sha12>`-only sweep protecting local checkouts.
  - Added `InstalledGithubPluginRecord` (`MAX_INSTALLED_GITHUB_PLUGINS = 16`, lenient per-record deserialization with strict ID/hex/repo validation), backup-recovery approval invalidation across all `installed` records, source-bound `PluginSourceIdentity` (`LocalFolder` vs `GithubRepo { repo_id, full_name }`), single-pass zero-TOCTOU `load_local_plugin_folder_with_content_sha256`, per-plugin `DevPluginManager` state + N simultaneous pending approvals + RAII single-flight fetch guard, local-folder precedence (and automatic shadow/conflict clearing), Dev-Mode off->on re-hydration, and `uninstall.rs` coverage.
- **Slice 3 (`feat/external-cs2-slice3`) — Unified Transactional GitHub Commands, Developer Mode UI, & Live E2E Verification:**
  - Refactored `apps/clipline-app/src/app/dev_plugins_cmd/` (`dto.rs`, `transaction.rs`, `dev_plugins_cmd.rs`) around a single testable `run_dev_plugin_handover` (`DevPluginHandoverHost`) replacing the duplicate `#[cfg(test)]` twin, and wired all 5 Tauri commands in `setup.rs`: `stage_github_plugin`, `check_update_github_plugin` (no lock across `.await`, single-flight, keeps running plugin active, re-stages dismissed backup-recovered plugins), `approve_github_plugin` (fresh installs forced `enabled = false`, new `<sha12>` cleaned on failure, superseded `<sha12>` cleaned only after commit), `dismiss_github_plugin_approval` (no capture restart), and `remove_github_plugin` (deletes `games.plugins.<id>` + cleans `plugins/<producer_id>` post-commit).
  - Added **Install from GitHub**, N-card pending approvals (`from_sha -> to_sha` on update, release tag vs unreleased branch commit), and installed GitHub plugin rows (permanent `"Unreviewed"` badge, shadowed/tampered/conflict notices, **Check update**, **Remove**) in `ui/index.html`, `ui/settings-dev-plugins.js`, and `ui/styles.css`, fixed empty-catalog orphaned CS2 banner refresh in `ui/settings-game-plugins.js`, and added 19 Rust + 6 Boa DOM contract tests.
- **Release ordering decision (2026-12-07):** The earlier M1-first Stable gate is explicitly waived for Nightly `1.0.16`: PR #355 removed the bundled CS2 plugin, Developer Mode defaults to off so no default install writes `plugin_data` v1, and Tauri's updater does not downgrade. Note for the next Stable release: `main` currently sits one commit ahead of `develop` (`17b2c14d`) and must be reconciled before fast-forwarding `main`.

## Checkpoint (2026-12-06): Plugin System M4 — Developer Mode, Volunteer SDK/CLI, & Host Image Proxy (`feat/plugin-m4-slice5`)

- **Approved M4 plan:** `docs/superpowers/plans/2026-12-05-plugin-m4-devmode-image-proxy.md` (committee-reviewed; Slices 1–4 merged to `develop` via PRs #350, #351, #352, #353; Slice 5 finishes frontend proxy wiring, CSS-mask fallback, exact CSP lockdown, and live verification).
- **Slice 1 (PR #350, `28101513`) — Trust provenance, handle-anchored local loader, CS2 override, & approval state machine:**
  - Added `PluginTrust` (`Bundled` / `LocalDev`) and `HostPresentationCapabilities` across `clipline-plugin-protocol` (`ids.rs`, `urls.rs`, `presentation.rs`, `manifest.rs`), isolating local CS2 overrides via distinct non-reserved `producer_id` + `game_key: "cs2"`.
  - Built handle-anchored no-reparse local plugin loader (`windows/mod.rs`) with immutable in-memory `PluginAssetSource::Snapshot` and strict PNG/WebP validation (`plugin_assets.rs`).
  - Added `GameIdentity::LocalPlugin`, multi-exe `WindowMatchRule`, host-injected CS2 Setup (`cs2_gsi`, `cs2_gsi_prompt_on_enable`, `cs2_gsi_status`), `DevPluginManager` permission-growth pause/approval state machine with backup-recovery invalidation, and fallible startup hydration.
- **Slice 2 (PR #351, `0fa442a2`) — Worker log capture, Dev Mode commands, & Settings UI:**
  - Captured worker `console.*` on `Ready` + init/step `Error` plus rolling last-64 KiB `stderr_tail` (snapshotted after `join_io_threads()`), buffered in `RuntimeState`-owned `PluginLogBuffer` (200 lines / 64 KiB, UTF-8 safe, excluded from `tracing` and support bundles).
  - Added 11 Dev Mode Tauri commands (`app/dev_plugins_cmd.rs`) with transactional handover (registry validation before GSI detach, `latest_old` rollback on save failure, no capture restart on Dismiss), executable-aware CS2 session teardown, and Windows live CS2 override E2E test.
  - Added `ui/settings-dev-plugins.js`, permanent `"Unreviewed local plugin"` badge in `ui/settings-game-plugins.js`, and `m4_dev_mode_ui_badge_approval_logs_and_catalog_invalidation` Boa DOM test.
- **Slice 3 (PR #352, `79709ade`) — Volunteer SDK & `clipline-plugin-test` deterministic CLI runner:**
  - Added `sdk/plugin-sdk/{package.json,index.d.ts,README.md}` (`MIT OR Apache-2.0`, exact wire/sidecar constants, volunteer quickstart & auth-stripped `.jsonl` capture recipe) guarded by `crates/clipline-plugin-protocol/tests/sdk_contract.rs`.
  - Added neutral `crates/clipline-plugin-runtime/src/bin/clipline-plugin-test.rs` + `tests/cli_runner.rs` with UTF-8 BOM stripping, exact integer-ms `ObsAnchor` timing, shared `encode_worker_frame` 1 MiB reply cap, `--json`, `--bundled`, `--golden`, `--settings`, and `--respawn-every N` byte-identical `PluginDataV1` + `state_json` verification.
- **Slice 4 (PR #353, `30c49d8c`) — Host image proxy `clipline-img`, scoped disk LRU, SSRF protection, & prefetch hooks:**
  - Added `apps/clipline-app/src/image_proxy.rs`: producer-scoped `sha256(scope + "\0" + normalized_url)` atomic single-file disk LRU (`<hash>.img`, no-reparse reads, startup `.tmp` sweep, re-sniff on read, zero disk writes on scroll, 64 MiB / 2,000 cap), strict PNG/WebP/JPEG (`SOF0..=SOF2`, `1..=2048`², `<= 2 MiB`) sniffer, exact CORS/cache headers (`Access-Control-Allow-Origin: http://tauri.localhost`, no `Vary: Origin`, `Cache-Control: private, max-age=86400` on 200 / `no-store` on errors), DNS-pinned unauthenticated SSRF-safe fetcher (`no_proxy()`, `Policy::none()`, `public_object_address`, race-free `tokio::sync::watch` single-flight, 4-active / 64-pending caps, 60s negative cache, mid-flight revocation re-check, immediate 404 on `mode=cache`), uninstall cleanup (`image-cache` in `uninstall.rs` + `hooks.nsh`), and Rust/Boa byte-for-byte URL parity test.
  - Added uninstalled-producer cache-only fallback in `plugin_assets.rs` / `library/scan.rs` using `normalize_remote_image_url`, registered `clipline-img` in `app/setup.rs`, and wired all 5 non-blocking prefetch/backfill hooks (`Event::Saved`, `export_clip`, post-lock `osu_api` per-clip enrichment, Review open `prefetch_clip_images`, and debounced `list_clips` background gallery backfill emitting `image-cache-updated`).
- **Slice 5 (`feat/plugin-m4-slice5`) — Frontend proxy wiring, CSS-mask fallback, & zero-third-party CSP:**
  - Locked `apps/clipline-app/tauri.conf.json` `img-src` to exact host-owned tokens (`'self' asset: http://asset.localhost clipline-img: http://clipline-img.localhost data:` — removing `https://assets.ppy.sh` and `https://ddragon.leagueoflegends.com`, no `blob:`, no `style-src` / `connect-src` widening).
  - Added `PlayerCore.imageProxyUrl`, `isHostImageProxyUrl`, `clipImageScope`, `clipImageProxyMode`, `clipImageProxy`, proxy-only remote `sink: "mask"` support, and full `proxyUrl` propagation across `ui/player-core.js`, `ui/app-core.js`, `ui/library-cards.js`, `ui/library-rails.js`, `ui/review-timeline.js`, and `ui/main.js` (closing the `galleryCardIcon` `type: "asset"` and osu! explicit `cover_url` host bypasses).
  - Gallery surfaces always request `mode=cache`; Review surfaces request `mode=fetch` for native providers (`league_of_legends`, `osu`) and any `producer_id` in `gamePlugins` (never inferring uninstalled status from `presentation === null`) and `mode=cache` for uninstalled producers.
  - Proxied remote timeline marker icons render via CSS `mask-image` (`--marker-img`) backed by an off-DOM `new Image()` (`crossOrigin = "anonymous"`) probe that restores the glyph fallback on `onerror`; `image-cache-updated` debounces a local-gallery `renderClips()` refresh without disrupting Review playback.
  - **Quality gates:** `$env:CI = "1"; cargo test --workspace` green (1,016 `clipline-app` unit tests + 225 `player_core` + 177 `ui_contract` + all integration/library crates), fresh-cache `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings` zero warnings, and `clipline-plugin-test --respawn-every 5` green on both bundled CS2 and local `my_cs2_tracker` override.
- **Release ordering reminder (carried from M2/M3):** M2/M3/M4 write `plugin_data` v1 into saved CS2 clip sidecars. Publish a **Stable** release containing M1 before cutting a Nightly or Stable release with M2/M3/M4.

## Checkpoint (2026-12-05): Plugin System M3 — Declarative Host UI Contracts: League & osu! Parity (`feat/plugin-m3-slice6-parity-audit`)

- **Approved M3 plan:** `docs/superpowers/plans/2026-12-05-plugin-m3-declarative-ui.md` (committee-reviewed by Fable 5.2 and GPT-6.2-Astra). Slices 1–5 merged to `develop` (PRs #344, #345, #346, #347, #348; `83a4af43`). Slice 6 adds cross-surface parity regressions and the automated dead-branch architecture guard.
- **Slice 1 (PR #344, `a134d62c`) — Plugin config, typed `PresentationManifest`, & `resolveImageRef`:**
  - Added `GamePluginSettings.config: BTreeMap<String, Value>` with lenient per-entry loading + iterative stack-safe recovery (`sanitize_unparseable_plugin_configs`) so corrupt `1e309` / deeply nested plugin configs never quarantine `settings.json`. Save-path validation enforces 64-key / 6-depth / 64 KiB / JS safe-integer bounds and complete 2 MiB `Init`-frame fit; active-plugin config threads into `PluginDriverConfig.settings_json` across recorder restarts and worker respawns.
  - Added typed, validated `PresentationManifest` (`src/game_plugins/presentation.rs`) shared by `GameProfileManifest` and `WorkerPluginManifest` (`to_profile_manifest` projects it), reconciling `FirstBrick` -> `structure` and dropping dead `play_rail.empty` / `gallery.card.subtitle`.
  - Added sink-typed `PlayerCore.resolveImageRef(raw, options)` (with M4 `proxyUrl` hook) and `<img class="marker-remote-icon">` with glyph fallback for remote `https://` timeline marker icons.
- **Slice 2 (PR #345, `e3e24d15`) — Dynamic manifest & stored search facets:**
  - Declared `search_facets` on League (`lol-type`) and CS2 (`map`); aligned `MAX_GALLERY_FACETS = DEFAULT_MAX_PLUGIN_FACETS` (32) with markup/spoofed-prefix validation in `library/scan.rs`; projected `plugin_summary` onto `ExportedClipInfo` so marker-inclusive trim exports are searchable immediately before rescan.
  - Replaced hardcoded `LOL_TYPE` in `ui/gallery-search-core.js` with `buildRegistry(plugins, clips)`, stable `{ id, producerId, key, value }` filter identity, deterministic collision disambiguation, case-insensitive matching, partial-prefix free-text preservation, and viewport-bounded scrollable `.gallery-search-menu`.
- **Slice 3 (PR #346, `b4e9754d`) — Bounded preview ticks, unified gallery cards, & generic timeline overlays:**
  - Added bounded `PluginPreviewTick` (`MAX_GALLERY_PREVIEW_TICKS = 64`) on `PluginClipSummary` across scan and trim export.
  - Isolated legacy League/osu! gallery card logic behind `adaptLegacyGalleryCard` + `PlayerCore.resolveGalleryCard`, deleted `MARKER_TICK_VARS` / `MARKER_IMAGES` / `MARKER_ICONS` in favor of manifest `glyph_icon` + host-owned `HOST_GLYPH_IMAGES` / `HOST_GLYPH_ICONS` / `CATEGORY_GLYPH_FALLBACK`, added `--mc-bookmark`, and unified `hasEnd` / open-end interval semantics while keeping timeline play-block highlights updating when the rail is hidden.
- **Slice 4 (PR #347, `9381fba0`) — Unified `#review-side-rail`, generic metadata panel, & visibility split:**
  - Fixed mixed-sidecar `plugin_data` v1 identity precedence ahead of legacy markers across `library/scan.rs`, `cloud/upload_request.rs`, `ui/app-core.js`, and `ui/player-core.js` (always preserving user bookmarks).
  - Separated uninstalled producer availability (`presentation === null`, `reviewEnabled === true`) from disabled review (`reviewEnabled === false`) and keyed v1 settings/presentation/timeline caches on `producer_id` while keeping `game_key` for attribution.
  - Added `PlayerCore.resolveMetadataGroups` (with isolated `adaptLegacyMetadataGroups`) and moved `renderGameMetadataPanel` + `styles.css` onto generic group types (`portrait`, `icon_strip` `.layout-stack`/`.layout-row`, `stats`, `key_values`, `partial_notice`) with zero `summoner_spells` / `item_build` checks.
  - Consolidated `#game-event-rail` + `#game-play-rail` into unified `#review-side-rail` backed by `PlayerCore.resolveReviewRail` (`group` / `events` / `intervals` / `none`) with Group Review top precedence, League/osu!/CS2 parity, and zero hardcoded `"Rounds"`.
- **Slice 5 (PR #348, `83a4af43`) — Declarative Settings dialog tabs & scoped host workflows:**
  - Extended `PresentationManifest` with `on_enable_workflow`, `row_notice_provider`, `checkbox_group` sections/items, `visible_when` / `label_when` predicates, and strict per-plugin ownership validation; declared full `settings_tabs` on League, osu!, and bundled CS2.
  - Replaced `GAME_PLUGIN_SETTINGS_TAB_DEFINITIONS`, specialized tab renderers, and all `plugin.id === ...` branches in `ui/settings-game-plugins.js` with a generic declarative control renderer + dynamic `#game-plugin-settings-tabs` backed by `HOST_STATUS_PROVIDERS`, `HOST_SETTINGS_WORKFLOWS`, and `HOST_ROW_NOTICE_PROVIDERS`.
- **Slice 6 (`feat/plugin-m3-slice6-parity-audit`) — Cross-surface parity & dead-branch audit:**
  - Added `m3_dead_branch_architecture_guard` (enforcing zero hardcoded League/osu!/CS2 branches across all 6 generic UI renderers) and `m3_cross_surface_parity_across_league_osu_cs2_group_uninstalled_and_mixed_clips` in `tests/ui_contract.rs`.
  - **Quality gates:** full `$env:CI = "1"; cargo test --workspace` green (992 `clipline-app` unit tests + 224 `player_core` + 175 `ui_contract` + 6 `library_groups` + 4 `gallery_search_core` + all library crates) and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings` zero warnings.
- **Release ordering reminder (carried from M2):** M2/M3 write `plugin_data` v1 into saved CS2 clip sidecars. Publish a **Stable** release containing M1 before cutting a Nightly or Stable release with M2/M3.

## Checkpoint (2026-12-01): Plugin System M2 Slice 6 — Recorder Integration, Race-Free Off-Loop Save, Gallery Bounds, Asset Allowlist, Tray Replay & Windows Gates (`feat/plugin-m2-slice6-integration`)

- Slices 1–5 merged to `develop` (PRs #340, #341, #342; `31e0ae06`). Slice 6 is implemented on `feat/plugin-m2-slice6-integration`.
- **Host asset & URL security (`20dcdfea`):** `apps/clipline-app/src/plugin_assets.rs` enforces per-producer `asset:` allowlists, rejects path traversal / symlinks / Windows reparse points on every segment, validates PNG/WebP magic bytes + ≤ 512 KiB + ≤ 1024×1024 (rejecting JPEG/SVG/HTML/EXE), enforces per-producer `remote_image_origins` (blocking League & osu! CDNs on CS2 sidecars), and validates `https://`-only links (paired with `open_plugin_external_url` Tauri command).
- **Dynamic `GameRegistry` + bundled CS2 (`c8137769`):** replaced both `OnceLock` statics (`PROFILES` & `CATALOG`) with `RwLock<Arc<GameRegistry>>`; registered bundled CS2 from `plugin-seeds/cs2/` (`replays_only`, `cs2_gsi` source, PNG icon validated through `PluginAssetPolicy`); duplicate executable registration is rejected; detection precedence holds (plugin > custom > Steam).
- **Gallery payload bounds, `get_clip_markers`, & standalone attribution (`908e0e41`):** `list_clips` strips raw `plugin_data` and emits compact `PluginClipSummary` (tested with 200 clips × ~500 KiB sidecars); `get_clip_markers` loads full sanitized `PluginDataV1` on Review open; standalone interval-only clips resolve `game_key`/`game_name` without `clipline-session.json` or a registered producer in both `library/scan.rs` and `cloud/upload_request.rs`.
- **Plugin driver, app-level CS2 GSI host, & race-free off-loop save (`c72e8140`):**
  - `plugin_driver.rs`: app-level `Cs2GsiHost` synced on startup/settings/CS2 setup (reports Clipline's own bound port as available, never busy) and stopped cleanly on exit/pre-update; dedicated driver thread with bounded ingress (max 64, oldest dropped + `telemetry_dropped` escalation) stamping `(seq, obs_recording_s, detection_generation)` at acceptance; `PluginSessionController` + `SaveFinalizer` live outside `service::run()`'s `StartupResize` loop so worker state & open intervals survive startup resizes and re-anchor cleanly.
  - Capture loop drains at most 8 poller/plugin messages per tick (`MAX_POLLER_DRAIN_PER_TICK = 8`).
  - Both replays (`.mp4.tmp`) and full sessions (`.mp4.recording`) stay pending through the plugin flush wait, then publish media + atomic `.markers.json` together under one `gc::lock_clip_mutations()`, releasing the lock BEFORE `emit_saved_clip` and feeding `StorageStatus` back into the capture loop's quota-reconciliation state.
- **UI `plugin_data` v1 rendering, CS2 UX polish, & tray replay (`28d3ad48`, `2fa5e02e`, `39066c2c`, `c6322529`, `ef51199e`):** `main.js` awaits `pluginStatusListenerReady` before invoking `frontend_ready`; `app/webview.rs` replays revisioned `PluginStatusSnapshot` (monotonic revisions, clears stale UI on hidden session end/exit); `review-player.js` loads full detail via `get_clip_markers`; `player-core.js`, `library-cards.js`, `library-rails.js`, and `review-timeline.js` render `plugin_data` v1 markers/intervals/card/facets + `partial` indicator + explicit-click `https://` links + mask/SVG glyph icons + round-number sublabels below `round_start` markers; CS2 defaults to disabled (`default_enabled: false`) so enabling it in Supported games triggers explicit GSI confirmation right away, its Settings tab is named **Setup** with `Detected CS2 folder location:` and a seeded folder picker, League-only review tabs stay scoped to `league_of_legends`, CS2 emits `round_start` markers instead of round interval bars, and `playRailPolicy` stays single-rail when Match events is active.
- **Windows M2 benchmark suite (`crates/clipline-plugin-host/tests/m2_benchmarks.rs`, run against staged `--profile plugin-host` worker `5,225,472` B / 4.98 MiB, 16 logical cores, `cpu_rate = 156`):**
  - Sustained CS2 GSI (500 `casual-round.jsonl` events): **idle RSS 7.99 MB** (gate ≤ 15 MB), **peak RSS 12.64 MB** (gate ≤ 40 MB), **p50 0.602 ms / p99 1.373 ms** (gate ≤ 15 ms), **5-step healthy save flush 1.838 ms** (well under 500 ms deadline).
  - Spinning-plugin CPU-cap stress test (watchdog disabled, paired 60 fps pacer over 120 frames / 2.0 s): expected cap **1.56%** system CPU, observed **1.81%** (28.9% of 1 core); **0 frame drops off** (max 17.16 ms) vs **0 frame drops spinning on** (max 16.67 ms) -> **0 additional drops**.
  - Watchdog + 3-strike breaker (50 ms CPU budget): kills at **77.0 / 84.9 / 96.3 ms**, trips breaker on strike 3 with actionable diagnostic.
  - Staged regular NSIS installer size from Slice 4: **11,929,371 B** (+1.12 MiB over 1.0.15 `10,759,237 B`, gate ≤ +2.50 MB); `scripts/verify-plugin-host.ps1` green.
- **Quality gates:** full `CI=1 cargo test --workspace` green (all 970 `clipline-app` unit tests + 218 `player_core` + 170 `ui_contract` + all library crates) and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings` zero warnings.
- **Release ordering reminder:** Slice 6 writes `plugin_data` v1 into saved CS2 clip sidecars. Per the M1/M2 plan, publish a **Stable** release containing M1 before cutting a Nightly or Stable release that includes Slice 6.

## Checkpoint (2026-12-01): Plugin System M2 Slice 5 — CS2 GSI Host Side, Replays-Only, osu! Launch Identity (`feat/plugin-m2-cs2-gsi`)

- Slices 1–4 merged to `develop` via PR #341 (`9bfd40ac`). Slice 5 is on `feat/plugin-m2-cs2-gsi`, not pushed yet.
- **Replays-only (`c5025a1e`):** `GameProfileManifest.replays_only` (validated to default to replays-only); `GamePlugin::settings()` clamps a saved `full_session`, so detection and every caller see the effective mode; Settings renders a fixed "Replays only" segment.
- **Plugin id normalization (`371ab8a3`):** keys already in the `clipline-plugin-protocol` id grammar are kept verbatim (`a__b` ≠ `a_b`); only legacy keys are normalized and never overwrite a valid key. JS mirrors it.
- **osu! launch identity (`12b078ec`):** runtime title history is `OsuTitleRecord { process: (pid, creation_time), event }`, deduped per launch; a title whose launch can't be identified is skipped. Retrieval scopes window + carry-forward to the launch showing a title at/last before the clip end. Persisted `OsuTitleEvent` is unchanged.
- **CS2 GSI host side (`01464a7d`):** `cs2_gsi.rs` loopback listener (Host/Origin checks, ACK-first incl. unauthorized, `auth` stripped, bounded `try_send` + `dropped_before`, header/body/timeout/connection/rate caps, `PortInUse` + free-port rebind); `cs2_config.rs` typed cfg installer (read-only plan → `Confirmed`/`Declined` apply, atomic sibling temp, SHA-256 drift, reparse rejection on every segment, `appmanifest_730.acf` discovery); `owned_file.rs` hash-guarded removal shared with uninstall; `games.cs2_gsi` settings (lenient load, backend-owned); `cs2_setup.rs` commands + Settings "Game events" tab (`pluginIds: ["cs2"]`) with in-app confirmation, rebind, browse, remove, restart notice.
- **Not yet live:** the listener has no runtime lifecycle and CS2 is not in the profile catalog, so the Game events tab and listener light up in Slice 6. Until then port availability is a bind-and-release probe (Slice 6 must make status come from the running listener, or the probe will report its own port as busy).
- **Next:** Slice 6 (dynamic registry incl. bundled CS2, plugin driver thread + bounded ingress, StartupResize-safe session, race-free off-loop save, gallery bounds, asset allowlist, tray replay, Windows gates).

## Checkpoint (2026-12-01): Plugin System M2 Slices 3 & 4 — CS2 Plugin, Worker Supervisor, Job Hardening, Packaging (`feat/plugin-m2-worker-cs2`)

- **Slice 3 (`41a6e8a3`):** Bundled CS2 plugin at `apps/clipline-app/plugin-seeds/cs2/` (`clipline-plugin.json`, `transform.js`, PNG icon), stripped `casual-round.jsonl` matching the `08cd6831` story, and synthetic defuse/explode/round-win-MVP/duplicate-heartbeat/camera-switch fixtures (`crates/clipline-plugin-runtime/tests/cs2_fixtures.rs`).
- **Slice 4 supervisor + Job (`20bd438e`):** `clipline_plugin_host::PluginSupervisor` — spawn-time and per-step wall/CPU watchdogs, dedicated stdin writer thread, bounded 64 KiB stderr drain, commit only after `req_id` + `session_generation` + schema/size validation, poison event skipped with `telemetry_dropped` on the next step, 3 failures / 60 s circuit breaker. `windows/plugin_job.rs`: `CREATE_SUSPENDED` → assign → resume (fail closed, child terminated), stdio-only `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, UI restrictions, `ActiveProcessLimit = 1`, 128 MiB memory cap, `KILL_ON_JOB_CLOSE`, `DIE_ON_UNHANDLED_EXCEPTION`, CPU hard cap. The worker disables Boa's loop-iteration cap (the watchdog is authoritative).
  - **Sharp edge (fixed):** child pipe ends are briefly inheritable process-wide, so a concurrent `std::process::Command` spawn (FFmpeg) can inherit them and keep stdout/stderr from ever reaching EOF. The kill path joins stdio threads with a 500 ms grace and detaches stragglers, so this can never hang the supervisor.
  - A worker that dies **between** steps is reaped before the next event (counts toward the breaker, no `telemetry_dropped`), so a healthy event is never discarded as poison.
  - Debug-build Job metrics with UI restrictions on (16 cores, `cpu_rate = 156`): idle RSS 11.36 MB, post-50-steps 12.02 MB, p50 0.876 ms, p99 1.550 ms.
- **Slice 4 locator + diagnostics (`6c8a923b`):** `clipline_plugin_host::locate` finds the worker next to the running exe (plain name, then target-triple sidecar name) and produces Settings-ready text; `launch_failure_hint` names antivirus (225/226), app-control policy (1260, 4551–4559, 4580–4582), missing, and access-denied/outer-Job failures. Deviation from plan: this lives in the neutral crate instead of `apps/clipline-app/src/plugin_host.rs` because nothing in the app calls it until Slice 6 (an app module would be dead code under `-D warnings`). Slice 6 wires it into Settings + recorder.
- **Slice 4 packaging (`d1826e5d`):** Nightly, Stable, and benchmark installer builds (including the zlib comparison bundle) run `stage-plugin-host.ps1` + `verify-plugin-host.ps1` and pass `--config tauri.plugin-host.conf.json`; Windows `ci.yml` stages + verifies after Clippy; `repository_security.rs` pins it all. Local release-style build: regular NSIS **11,929,371 B** (+1,170,134 B over the 1.0.15 baseline), and the NSIS script installs `$INSTDIR\clipline-plugin-host.exe` and deletes it on uninstall. The worker is unsigned like `Clipline.exe` (no Authenticode yet); include it when Azure Artifact Signing lands.
- **PR #341 review fixes (Devin):** CS2 round intervals close on the **first** `over` snapshot by the active round's stored id (CS2 can advance `map.round` on that snapshot), result heartbeats never rewrite a closed round, joining on the result screen makes no interval, and a late winner (later heartbeat or `gameover`) is attached badge-only. `Math.random()` is reseeded per step from `(rng_seed, req_id)` so respawns reproduce the stream; the worker rejects a non-increasing `req_id`, and cross-respawn monotonicity is owned by `PluginSupervisor`. `clipline-plugin-runtime` is now `#![forbid(unsafe_code)]` (sandbox natives are `fn` pointers over `Context::insert_data` state). `verify-plugin-host.ps1` bounds the Hello read to 5 s.
- **Gotcha:** `cargo fmt -p clipline-app` reformats ~100 files (the app crate isn't on current rustfmt). Never run it as part of a narrow change.
- **Next:** Slice 5 (CS2 GSI listener + typed `.cfg` installer + uninstall + osu! PID/creation-time), then Slice 6 (recorder integration incl. the Settings worker diagnostic, race-free off-loop save, gallery bounds, PNG/WebP `asset:` allowlist, tray replay, final benchmarks).

## Checkpoint (2026-12-01): Plugin System M2 Slices 1, 2 & 2b — Early Boa Measurement Spike (`feat/plugin-m2-worker-cs2`)

- **Approved M2 TDD plan:** `docs/superpowers/plans/2026-12-01-plugin-m2-worker-cs2.md` (unanimously approved by Fable 5.2 and GPT-6.2-Astra).
- **Slice 1 (`a74e3635`):** Typed `PluginDataV1`, `PluginMarkerLog` (ongoing intervals retained across replay pruning and clamped with `estimated: true` while remaining open in live state; stable-ID upserts; ordered `[EndMatch, StartMatch]`; snapshot active at `end_s`), `crop_plugin_data_v1` (rebased v1 with whole-match card/metadata dropped, unknown/malformed still dropped), `fit_plugin_data_to_budget` (count caps, 2 MiB plugin / 8 MiB sidecar ceiling, non-local shed first, `partial: true`, core/bookmark/mute always preserved), and atomic plugin-aware `write_marker_sidecar`.
- **Slice 2 (`91851f25`):** Neutral `crates/clipline-plugin-protocol` (`[a-z0-9][a-z0-9_]{0,63}`, bounded pre-newline JSONL framing with 1 MiB step / 2 MiB init encoded-frame caps, adjacently tagged `HostMessage`/`WorkerMessage`) and `crates/clipline-plugin-runtime` (`boa_engine 0.21.1` with rejecting `ModuleLoader`, strict synchronous `JobExecutor`, deterministic `Date`/`Math.random`, removed `WeakRef`/`FinalizationRegistry`, `RuntimeLimits`, hand-rolled bounded `console`).
- **Slice 2b Windows Measurement Spike (GO on `boa_engine 0.21.1` — all gates cleared with wide margin):**
  - Custom `[profile.plugin-host]` (`opt-level = "z"`, `lto = "thin"`, `codegen-units = 1`, `strip = true`) + overlay `apps/clipline-app/tauri.plugin-host.conf.json` + `scripts/{stage,verify}-plugin-host.ps1` (keeps `tauri.conf.json` clean so plain `cargo test --workspace` / Clippy / `cargo run` work on fresh checkouts).
  - Uncompressed `clipline-plugin-host.exe`: **5,221,376 bytes (4.98 MiB)**.
  - Regular NSIS installer (`Clipline_1.0.15_x64-setup.exe` with `clipline-plugin-host.exe` bundled): **11,924,358 bytes** vs Nightly 1.0.15 baseline **10,759,237 bytes** -> **+1,165,121 bytes (+1.11 MiB)** compressed delta (gate: ≤ +2.50 MB).
  - Worker idle RSS (after `ready`, under active Job CPU hard cap `cpu_rate = 156` on 16 logical cores): **7.42 MB** (gate: ≤ 15 MB); post-50-steps RSS: **7.84 MB** (gate: ≤ 40 MB).
  - Step latency under real 25%-of-one-core Job CPU hard cap: **p50 = 0.200 ms**, **p99 = 0.458 ms** (gate: ≤ 15 ms).
- **Next:** Execute M2 Slice 3 (bundled CS2 `transform.js` + stripped `casual-round.jsonl` + synthetic fixtures), Slice 4 (full supervisor, Job UI restrictions, spawn-time watchdog, workflow wiring), Slice 5 (CS2 GSI listener + typed `.cfg` installer + uninstall + osu! PID/creation-time), and Slice 6 (recorder integration, race-free off-loop save, gallery bounds, PNG/WebP `asset:` allowlist, tray replay, final benchmarks).

## Checkpoint (2026-12-01): Plugin System Design Spec + M1 Sidecar Safety (`feat/plugin-m1-sidecar-safety`)

- **Approved design spec:** `docs/superpowers/specs/2026-12-01-game-tracker-plugin-system-design.md` (reviewed & approved by Fable 5.2 and GPT-6.2-Astra). Defines the 3-layer community plugin boundary: pure synchronous JS event derivation in an isolated `clipline-plugin-host.exe` worker, host-owned connectors/I/O, and declarative host-rendered UI across all 6 surfaces, keeping League of Legends and osu! native in Rust and using CS2 as the first bundled JS plugin pilot.
- **M1 TDD plan & implementation (`docs/superpowers/plans/2026-12-01-plugin-m1-sidecar-safety.md`):**
  - `clipline-events`: added opaque `plugin_data: Option<serde_json::Value>` on `ClipMarkers` (keeping `GameId` and `EventKind` closed and `Copy`), neutral `extract_audio_metadata`, `patch_marker_sidecar_bytes`, `patch_json_object_bytes`, and moved `crop_markers`/`crop_play`/`has_marker_sidecar_content` to neutral `clipline-events` (dropping opaque `plugin_data` on derivative trims).
  - `compilation.rs`: switched both `compilation_input` and `compilation_fingerprint` to `read_audio_metadata_checked` so unsupported future `plugin_data` never unmutes `selected_audio_track_ids: []` and corrupt sidecars fail closed.
  - Lossless in-place JSON patching for `library/audio_selection.rs`, `osu_enrichment.rs`, and `service/session.rs` (via locked `clipline_storage::update_session_metadata`), preserving unknown top-level keys, nested fields (e.g. future `bookmarks[].label`), and opaque `plugin_data`.
  - Lenient `ClipGame.queue` deserialization in `library/types.rs` so unknown future `LeagueQueueCategory` values degrade `queue` to `None` instead of losing session game attribution in Library and Cloud.
- **Verification:** `CI=1 cargo test --workspace` green (all crates + 896 `clipline-app` unit tests) and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings` clean.
- **Next:** Merge M1 into `develop` (and release in Stable before any writer emits `plugin_data`), then draft and execute the M2 plan (`clipline-plugin-host.exe` + `plugin_data` v1 + CS2 GSI pilot + Windows benchmarks).

## Checkpoint (2026-11-30): Nightly 1.0.15 published

Published [Nightly 1.0.15](https://github.com/Clipline-CC/clipline/releases/tag/nightly) from `develop`
commit `a25f581a2bd98bc97be653753ba20116215f7bea` (PR #338), with the immutable tag `nightly-v1.0.15`.
It ships:

- **YoloMouse cursor-effects capture (#326; PRs #329, #330, #332–#334, #336, #337):** the opt-in
  "Record YoloMouse cursor effects", the allowlisted overlay WGC with a premultiplied D3D11
  composite, and the one-time prompt when YoloMouse is installed.
- **PR #335:** CI on self-hosted runners. This release ran its checks and build on Blacksmith, and
  signing and publishing on GitHub-hosted Windows runners.

Cargo, Cargo.lock and Tauri agree at `1.0.15`.

**WebView2 re-review:** Edge Stable is still `158.0.4370.45` (Stable 158 Update 1, November 25), and
the WebView2 runtime notes list nothing newer than 158 (159 is Preview only). The pinned CAB, size
(`438,192,275` bytes), SHA-256 and the review window `2026-11-30` to `2026-12-30` are unchanged.
`scripts/verify-webview2-runtime.ps1`, the workspace tests (2079 passed) and fresh-cache
warning-denied Clippy all passed.

[Nightly Release run 46570300860](https://github.com/Clipline-CC/clipline/actions/runs/46570300860)
passed `checks`, `build`, protected artifact-only `sign / sign`, and `publish` with its
public-download verification. The signing gate was approved after reviewing all five unsigned files:

- both installers at ProductVersion/FileVersion `1.0.15`;
- both manifests at `1.0.15`, with empty signatures and `nightly` URLs;
- notes naming `a25f581a`.

The rolling `nightly` prerelease targets the exact commit above with seven assets. Independent public
downloads are byte-identical to the reviewed unsigned installers:

- `Clipline_1.0.15_x64-setup.exe`: `10,759,237` bytes, SHA-256
  `80abf98472f2a5995c7633e05435a6f0460894a9dad88393f8be24553dba31c4`
- `Clipline_1.0.15_x64-standalone-setup.exe`: `382,260,188` bytes, SHA-256
  `d7f78553ff103b8fa1671e8b3a4e260326164f88439c4a7131cc73cf6d7f648e`

Both manifests' minisign signatures (prehashed `ED`, key ID `89E05097264BE6E6`, matching
`tauri.conf.json`) and trusted comments match the `.sig` assets.

## Checkpoint (2026-11-30): YoloMouse cursor-effects capture (#326, 6 slices)

YoloMouse 1.26+ draws trails, 3D cursors and Vanguard "Passive" cursors in its own topmost
click-through window. Per-window WGC therefore recorded no trail, and in League/VALORANT
Passive mode no cursor at all. Plan: `docs/superpowers/plans/2026-11-30-yolomouse-overlay-capture.md`
(PR #329). Shipped in PRs #330 (neutral policy), #332 (D3D11 blend), #333 (composited
capture), #334 (setting + wiring) and #336 (one-time prompt).

- **Design:**
  - `OverlayCompositedCapture` (`crates/clipline-capture/src/windows/overlay_capture.rs`)
    keeps the game's client-area WGC.
  - While the allowlisted window (`YoloMouseClass` / `YoloMouseOverlay` / `YoloMouse.exe`)
    is shown, it holds the latest frame of a second WGC session on it: 3 buffers, cursor
    not captured, no copy.
  - `OverlayBlender` composites it onto a pooled copy of each game frame: premultiplied
    over, scissored to the overlay ∩ client area, compiled with `D3DCompile`.
  - Overlay-only changes recompose from the pristine game frame after 25 ms of game idle,
    with monotonic timestamps.
  - Growing the overlay reopens the session; session generations keep composite keys
    distinct.
- **Setting and prompt:**
  - `record_cursor_overlays` is off by default (Settings → Capture). It is wired into the
    Windows 11 WGC path and the Windows 10 fallback's window phase. Windows 10 Desktop
    Duplication records the overlay either way, which is documented in the hint and in
    `ddoc.md`.
  - The one-time prompt (`app/cursor_overlay_prompt.rs`) appears when YoloMouse's Steam
    manifest (app 1283970) or its overlay window is seen.
  - Either answer is final and is saved atomically with the backend-owned
    `cursor_overlay_prompt_answered`.
  - Answering never restarts the recorder, so the replay buffer is kept. The choice applies
    from the next game, or once recording is turned off and on.
- **Rejected alternatives:**
  - YoloMouse DIRECT + Always: the pointer flickers.
  - Generic monitor capture: records Discord overlay DMs and DWM animations.
  - `IncludeSecondaryWindows`: the overlay has no owner.
- **Measured (League Practice Tool, windowed 1920×1200, 5120×1440 monitor, RX 6700 XT,
  YoloMouse trail):** compared with the setting off, Clipline uses **+1.5 GPU points** (all
  engines: 17.7 → 19.2 %), **+107 MB VRAM** (164 → 271 MB; three monitor-sized overlay
  buffers ≈ 88 MB plus output textures) and **+0.19 % CPU of all 16 threads**. League's own
  FPS counter showed no visible change between the phases (observed, not logged). The live
  smoke test held the overlay attached for 900/900 frames at 60 fps; clips show the trail
  with clean translucent edges.
- **Tools:**
  - `cargo run -p clipline-capture --example overlay_smoke -- --window "League of Legends (TM) Client"`
    records the composited frames.
  - The device test `composites_the_overlay_and_drops_it_when_the_overlay_closes` (skipped
    on CI) drives a real layered window.

## Checkpoint (2026-11-30): PR/push CI on self-hosted Proxmox runners

`ci.yml` and `security.yml` now run trusted events on two persistent self-hosted runners on
Dain's Proxmox server (PR #335). Nightly and Stable builds **stay on Blacksmith**, and release
signing stays on GitHub-hosted runners.

| Runner | VM | Labels |
|---|---|---|
| `ci-windows` | Windows Server 2025 (evaluation, expires 2027-05-29, one rearm left), 8 vCPU / 16 GB | `self-hosted, Windows, X64, clipline-windows` |
| `ci-linux`, `ci-linux-2` | one Ubuntu 24.04 VM, 6 vCPU / 8 GB | `self-hosted, Linux, X64, clipline-linux` |

- **Routing:** pushes, schedules and same-repo PRs go to self-hosted runners. Fork PRs and
  Dependabot PRs (whose new crates' build scripts are untrusted code) use GitHub-hosted runners.
  **Fallback:** set the repository variable `CI_RUNNERS=github-hosted` to send everything to
  GitHub-hosted runners, e.g. when the home server is down.
- **Self-hosted job setup:**
  - Rust comes from the runner user's rustup through a native-shell step (bash on Linux, pwsh on
    Windows; the Windows service has no bash for `dtolnay/rust-toolchain`).
  - `RUSTUP_TOOLCHAIN=stable` keeps lints in line with GitHub-hosted.
  - `CARGO_TARGET_DIR` is `~/clipline-target/<runner name>`, outside the checkout, which
    `actions/checkout` cleans with `git clean -ffdx`. It is wiped once it passes 15 GB (Linux)
    or 40 GB (Windows).
  - `rust-cache` and the apt ffprobe install are skipped (ffmpeg is preinstalled, and there is no
    sudo).
  - Nightly's restore-only `clipline-shared` cache is therefore no longer refreshed by CI.
- **Environment:**
  - Isolated bridge. Egress is HTTPS/HTTP, DNS, and NTP to a few public time servers; no
    SSH/LAN.
  - Runner services use standard (non-admin) users; Windows jobs run in a session-0 service
    station.
  - Two tests adapt to that: the private-clipboard test reuses the service station when
    creating one is denied, and `monitor_on_another_adapter_is_unsupported` skips when DXGI
    reports outputs unavailable (`0x887A0022`).
  - No secrets live on these machines; never add signing or updater keys.
  - Nightly PBS backups keep the last 3.
- **Infra changes** go through Dain's Home Server Manager agent.

## Checkpoint (2026-11-30): Nightly 1.0.14 published

Published [Nightly 1.0.14](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
from `develop` commit `310339ab565bddcbe6b82cd7b1a95501ee3d7d55` (PR #327), with
immutable tag `nightly-v1.0.14`. It ships PRs #321–#323 (the 3-slice open-window and
peak RAM reduction below: WebView2 browser args + hardened settings + idle-only trim,
gallery DOM teardown on Review + deferred group preload + Settings park/restore +
off-viewport poster eviction + CSS/Settings hygiene, and `window_previews` D3D11 idle
drop/GPU mip downscale + 1-worker `-threads 1` poster FFmpeg + two-pass `concat` group
compilation + streaming support bundle + WIC cloud avatar downscale + HTTP pool caps),
plus docs PRs #316, #320, #324 (README docs host), and #325. Cargo, Cargo.lock and Tauri
agree at `1.0.14`.

WebView2 re-review: Edge Stable is still `158.0.4370.45` (November 25 Update 1), so the
pinned CAB, size (`438,192,275` bytes) and SHA-256 are unchanged; review window
`2026-11-30` to `2026-12-30` (`scripts/verify-webview2-runtime.ps1`, workspace tests, and
warning-denied Clippy all passed).

[Nightly Release run 46513293982](https://github.com/Clipline-CC/clipline/actions/runs/46513293982)
passed `checks`, `build`, protected artifact-only `sign / sign` (approved after reviewing
all five unsigned files: both installers at `1.0.14`, manifests with empty signatures and
`nightly` URLs, notes naming `310339ab`), and `publish` with its public-download
verification. The rolling `nightly` release targets the exact commit above with seven
assets. Independent public downloads are byte-identical to the reviewed unsigned
installers (`Clipline_1.0.14_x64-setup.exe`: `10,716,381` bytes, SHA-256
`366096855923955bc27659e1b05d2ef73db5ac2f4bc0b597aaf722354a5344e5`;
`Clipline_1.0.14_x64-standalone-setup.exe`: `382,262,805` bytes, SHA-256
`48034998a444c0aa7ddd41995c3b35424779e6cf8b04f66f777eb29597462bf2`), and both manifests'
minisign signatures (prehashed `ED`, key ID `89E05097264BE6E6` matching `tauri.conf.json`)
and trusted comments match the `.sig` assets.

## Checkpoint (2026-11-30): Open-window & peak RAM reduction (3 slices, PRs #320–#323)

All 3 slices of the open-window & peak RAM reduction plan
(`docs/superpowers/plans/2026-11-30-ram-reduction.md`, PR #320 `04971958`) are merged onto
`develop` (`aad9b2f8`), keeping `ReplayStorageMode::Memory` default and F6 instant replay during
`FullSession` intact, each advisor-reviewed with Ubuntu CI, Windows CI, `rustsec`, and Devin Review
passing:

- **Slice 1 — PR #321 (`3daff03f`):** Added neutral `#[cfg(any(windows, test))]`
  `webview_additional_browser_args()` preserving all `wry 0.55.1` defaults
  (`--autoplay-policy=no-user-gesture-required` + `msWebOOUI,msPdfOOUI,msSmartScreenProtection` in
  a single `--disable-features=` switch) while disabling unused Chromium features
  (`SpareRendererForSitePerProcess`, `BackForwardCache`, `Translate`, `OptimizationHints`,
  `MediaRouter`, `DialMediaRouteProvider`, `AutofillServerCommunication`, `HeavyAdIntervention`,
  `PrivacySandboxSettings4`) and adding `--disable-extensions --disable-component-update
  --disable-background-networking --disable-sync --disable-default-apps --no-first-run
  --metrics-recording-only --renderer-process-limit=1`. Hardened `CoreWebView2Settings` on every
  `build_main_window` (`DevTools` debug-only, autofill/pinch-zoom/swipe-nav/status-bar/error-page
  off), and added idle-only Windows `trim_current_process_memory()` (`HeapCompact` +
  `SetProcessWorkingSetSizeEx`) strictly gated on `!recording` (and recorder teardown completion).
- **Slice 2 — PR #322 (`1ae02af0`):** Cleared hidden gallery DOM on `openClip()` while restoring
  gallery scroll position on `closeReview()` (verified live by Blacksmith Proof: 0 cards/0 posters
  in Review vs 60 cards/26 posters on base), switched `#group-preload-video` to `preload="none"`
  with eager poster staging and deferred `src` arming only within 5 s of clip end while playing,
  added dedicated `parkReviewPlaybackForSettings()` / `restoreParkedReviewPlayback()` (preserving
  `currentClip`, trim handles, and audible direct playback on trackless/cloud clips), evicted
  far-off-viewport gallery poster `img.src` while keeping `DEFAULT_PAGE_SIZE = 60` and instant
  `posterCache` restore, added `loading="lazy"` + `img.src` teardown to League/osu! rails, disabled
  spellcheck on `#support-description`, paused `.rail-game.active::before` animation on window
  blur, scoped `.card-play svg` drop-shadow to hover, deferred hidden Settings game-list DOM
  rendering (while seeding `ensureGamePluginDefaults()` upfront), skipped redundant
  `syncGamePluginCatalog` gallery rebuilds, and slowed `memory_status` polling from 2 s to 5 s.
- **Slice 3 — PR #323 (`aad9b2f8`):** Added 15 s idle eviction for `window_previews.rs`'s
  dedicated `ID3D11Device` + GPU mip downscale (`GenerateMips`) with bounds guarding and CPU
  fallback, lowered poster extraction to 1 concurrent FFmpeg with `-threads 1` before `-i`,
  rewrote group compilation to two-pass per-clip normalization + `-f concat -safe 0 -c copy`
  (eliminating up-to-64-input FFmpeg RAM spikes and the 32 KiB Windows command-line limit, using
  escaped absolute `file:` URLs verified on real FFmpeg in `#`/apostrophe paths, plus PID-checked
  stale `.compilation-*` staging cleanup), streamed redacted support-bundle logs directly into
  `ZipWriter` with incremental SHA-256 and pre-UTF-8 1 MiB record caps, downscaled oversized cloud
  avatars to <=64×64 PNG via Windows WIC (16,384 px ceiling, zero new crates), lowered
  `CLOUD_THUMBNAIL_MAX_BYTES` from 10 MiB to 2 MiB, and tightened `reqwest` idle pools.

Live benchmark on the 122-clip library (`develop` @ `aad9b2f8` vs pre-RAM baseline `a5c7b294`, cold
open Gallery idle, not recording):
- **Total Private WS:** `183.3 MB` → **`158.1 MB`** (`-25.2 MB`, `-13.7%`: renderer `77.6 → 68.4 MB`,
  gpu-process `52.5 → 42.4 MB`, browser `28.0 → 24.7 MB`, Rust `13.0 → 11.8 MB`).
- **Total Private Commit (`PrivateUsage`):** `299.1 MB` → **`246.2 MB`** (`-52.9 MB`, `-17.7%`;
  gpu-process commit `123.8 → 96.9 MB`), confirming real memory reduction beyond working-set trim.
- Verified live `msedgewebview2.exe` command line includes `--autoplay-policy=no-user-gesture-required`,
  `SpareRendererForSitePerProcess`, and `--renderer-process-limit=1`.

Sharp edges to remember:
- **`wry 0.55.1` replaces default browser args:** never set `additional_browser_args` without
  keeping `--autoplay-policy=no-user-gesture-required` and `msWebOOUI,msPdfOOUI,msSmartScreenProtection`
  in a single `--disable-features=` switch; keep args identical across WebView2 tray recreates.
- **FFmpeg concat demuxer & `#` paths:** always emit escaped absolute `file:` paths in concat
  playlists (`ff_make_absolute_url` splits relative playlist paths at `#`).
- **Manual/live smoke recommended:** Review peak RAM in long multi-track & group clips, opening
  Settings over Review (both multi-track and trackless/cloud clips), HEVC/AV1/H.264 playback,
  `scripts/gate-review-audio-alignment.ps1 -Attach`, and tray/stop idle memory drop.

## Checkpoint (2026-11-30): Nightly 1.0.13 published

Published [Nightly 1.0.13](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
from `develop` commit `bd5dc5ef8df685fc052971c1772b2cbe494d9211` (PR #315), with
immutable tag `nightly-v1.0.13`. It ships PRs #302 (review audio sidecars aligned with
the video on every path), #305–#308 and #310–#313 (the eight-slice performance,
smoothness and reliability overhaul below), #309 (Cloud Files test sync-root
serialization), #301 (chrono → jiff) and #299 (Dependabot bumps), plus CI #300
(Blacksmith runners). Cargo, Cargo.lock and Tauri agree.

WebView2 re-review: Edge Stable is still 158.0.4370.45 (November 25), so the pinned
CAB, size and hash are unchanged; review window 2026-11-30 to 2026-12-30. The release
was prepared on the macOS dev box, which has no Rust toolchain: workspace tests,
Clippy and the runtime preflight ran in PR #315's Ubuntu/Windows CI and again in the
release workflow. The standalone playback check was not rerun (same runtime as
1.0.12).

[Nightly Release run 46383180093](https://github.com/Clipline-CC/clipline/actions/runs/46383180093)
passed checks, build, protected artifact-only signing (approved after reviewing the
five unsigned files: both installers at 1.0.13, manifests with empty signatures and
`nightly` URLs, notes naming `bd5dc5ef`) and publication. The rolling release targets
the exact commit above with seven assets. Independent public downloads are
byte-identical to the reviewed unsigned installers, and both manifests' minisign
signatures (prehashed `ED`, key ID matching) and trusted comments verify under the
committed public key; the `.sig` assets match the manifests. Regular installer:
10,713,111 bytes; standalone: 382,201,919 bytes.

## Checkpoint (2026-11-29): Performance, smoothness & reliability overhaul (8 slices, PRs #304–#313)

All 8 slices of the codebase-wide performance, UI smoothness, and reliability overhaul
(`docs/superpowers/plans/2026-11-29-performance-smoothness-reliability.md`, PR #304 `090dfd61`)
are merged onto `develop` (`716c27c6`), each reviewed by Opus Advisor + Greptile Review with
Ubuntu and Windows CI green:

- **Wave A**
  - **Slice 4 — PR #306 (`fd9babb6`):** Cached verified FFmpeg manifests, deferred hardware MFT
    ranking off startup, sped up encoder probes, and replaced `reg.exe` subprocess probes with
    Win32 `RegGetValueW`. Verified with real GPU `mft_probe` (4/4 in 0.77 s on RX 6700 XT) +
    24/24 FFmpeg tests; Greptile 5/5 (0 findings).
  - **Slice 1 — PR #305 (`55d5e8e1`):** Moved the review timeline playhead onto a 60 fps
    composited transform, coalesced wheel/scrub inputs, built timeline layers off-DOM, and fixed
    zoom/seek/shortcut edge cases (`Alt+Up/Down`, Space replay at `trimEnd`, marker contrast).
  - **Slice 8 — PR #307 (`958dd453`):** Enabled interleaved >2 GiB MP4 trims with buffered I/O
    and durable finalize (`finalize_with_sync`), added crash-recovery and buffer/storage hardening,
    and resolved offline OneDrive/Cloud Files placeholders via metadata-only
    `GetFinalPathNameByHandleW` handles.
  - **CI fixture fix — PR #309 (`b3ccd81e`):** Serialized Windows Cloud Filter sync-root
    registration in `crates/clipline-storage/src/windows/cloud_fixture.rs` (`SYNC_ROOT_LOCK`) to
    eliminate parallel `0x80070490` test flakes on Windows CI.
- **Wave B**
  - **Slice 2 — PR #308 (`1f268041`):** Hardened the #110 review audio sidecar reducer
    (per-instance drift/claim edge cases) and fixed async clip-action/rename/source-switch races
    while preserving `review-audio-output.js` as the sole writer of `.muted`.
  - **Slice 7 — PR #311 (`9f0100f9`):** Added BGRA/NV12 GPU texture pooling and `ReadbackRing`
    in `clipline-capture`, switched the MFT encoder pump to event-driven drains, offloaded WASAPI
    audio device recovery off the capture hot path, and wired durable full-session finalize
    (keeping F6 replay saves non-blocking). Verified with 356/356 real hardware WGC/MFT/WASAPI
    tests on RX 6700 XT; Greptile 5/5 (0 findings).
  - **Slice 6 — PR #310 (`60b82d95`):** Serialized recorder lifecycle/quit with generation guards
    (including quit-during-update), trimmed game detector polling allocations (500 ms cadence),
    made hotkey dispatch lock-free, and hardened League of Legends + osu! enrichment plugins
    (including exact-start osu! title precedence).
- **Wave C**
  - **Slice 3 — PR #312 (`04d3b5fe`):** Replaced non-composited `box-shadow`/`filter` animations
    with `opacity`-only composited halos (`isolation: isolate; z-index: -1` on
    `.rail-game.active::before`), added `content-visibility: auto` on `.card`, isolated group-rail
    poster loading & search debouncing, coalesced Settings draft syncs & rAF region dragging, and
    fixed group-picker duplicate export / cloud-open / first-run device-load races. Greptile 5/5
    (0 findings).
  - **Slice 5 — PR #313 (`716c27c6`):** Offloaded blocking backend IPC onto `spawn_blocking`
    while preserving lock ordering (`CLOUD_SETTINGS_SAVE_LOCK` -> `CLIP_MUTATION_LOCK`), added
    buffered diagnostics with immediate `WARN`/`ERROR` flushes and explicit exit flushes,
    separated clipboard vs. group-compilation cancellation (preserving synchronous `exports.begin()`
    ordering), added a shared single-pass MP4 metadata reader, deferred audio-preview startup
    pruning safely (flight lock + 1 h `.tmp` age gate), coalesced cloud asset downloads with
    streaming limit enforcement (~1 MiB write batches), and reused upload hashes + pinned HTTP
    clients (with DNS pin eviction on connect errors). Greptile 5/5 (0 findings).

Sharp edges to remember:

- **Tauri `App::run` exit semantics:** `App::run` exits via `process::exit` after `RunEvent::Exit`,
  so locals in `run()` (including `_diagnostics_guard`) are never dropped. Always call
  `flush_diagnostics()` explicitly on exit/restart/update-install paths.
- **UI contract helper matching:** `css_rule_body` and `js_function_body` in
  `apps/clipline-app/tests/ui_contract.rs` match the *first* substring occurrence — place new
  pseudo-element/modifier CSS rules (e.g. `.rail-game.active::before`, `.cloud-card .card-thumb`)
  **after** base rules.
- **Manual/live smoke still recommended after merge:** review audio alignment gate
  (`scripts/gate-review-audio-alignment.ps1 -Attach` and `-Mutant SkipClaim`), `.rail-game.active`
  halo & `.card` hover appearance by eye, RAM readout filling on launch, region drag & mid-mic-test
  Settings close, 10+ min live recording + WASAPI device hot-swap, and tray quit during an active
  full session verifying `.markers.json`/bookmarks survive.

## Checkpoint (2026-11-29) — offline clip quota protection in PR #307

Quota protection resolves an offline clip's stored Windows path through its reparse point
using a metadata-only handle. The Windows Cloud Files tests cover both a differently cased
alias that must stay protected and two case-distinct entries that quota can handle separately.
If Windows cannot resolve a known offline clip's path, quota cleanup returns an error before
deleting clips.

## Checkpoint (2026-11-28): review audio alignment (#110) on `feat/review-audio-alignment`

Review audio sidecars are never audible while out of alignment with the video, on every
path the July attempt failed: scrubs during playback (D1), volume/mute mid-seek (D2),
track switches (D3) and overlapping switches (D4). Plan:
`docs/superpowers/plans/2026-11-29-review-audio-alignment.md` (revision 5); every slice
had a Gemini 4 Neon design review and code review, findings tabled in the plan.

- **Architecture.** One pure reducer, `PlayerCore.audioOutputReduce` in
  `ui/player-core.js`, owns every audio decision: output mode, the active and prepared
  sets, transport, seek gate, per-sidecar alignment claims, the track-selection request
  and single-flight preparation. `ui/review-audio-output.js` is the only writer of
  `.muted` and applies each transition synchronously in three phases (mute, commands,
  unmute), attaching **live samples** of the video and every sidecar to each event at
  apply time. That makes every later event post-claim evidence, so a claim only clears
  on evidence, never on a timer. `review-player.js` dispatches events and follows the
  reducer's reports (`selectionApplied`, `requestFailed`, `ffmpegMissing`, `rollback`).
- **Seek gate.** `seekReviewVideo` dispatches `videoSeekStart` before every executed video
  seek. The native `seeking` event, or any sample showing the video seeking, covers
  browser-initiated seeks (Play on an ended clip). `videoSeeked` re-plans every sidecar.
- **Playing claims** seek ahead by a per-instance adaptive lead and clear within 0.04 s;
  aligned sidecars re-claim only past 0.10 s. There is an end zone, stalled-seek retries,
  play-rejection retry with `playId`, and rollback to direct.
- **Switches.** Measured: seeks take 1-40 ms and `play()` starts in 2-3 ms in WebView2.
  The old set plays until the prepared set has aligned with evidence and is promoted
  atomically. Stale results create nothing; superseded requests dispose their elements.
- **Removed:** the async activation chain, the preview queue, the legacy sidecar sync,
  `sidecarRealignmentForced`, `reviewAudioMode`, `activeReviewAudioSidecars` and
  `reviewAudioSidecarGeneration`.

Verification:

- Workspace tests are green and fresh-cache Clippy is clean. Each reducer property in
  `tests/player_core.rs` is paired with a targeted mutant it must reject; executor tests
  drive the real `review-audio-output.js` against mock media.
- `scripts/gate-review-audio-alignment.ps1 -Attach` **passes** on the dev build: the
  audit (every unmute legal) and the sampler (no sidecar audible while seeking) both
  hold across playing and paused scrubs, volume mid-scrub, sidecar switches and
  overlapping switches. With `-Mutant SkipClaim` it fails in the audit, which is the
  negative control.
- On the 2.6 h session, scrubs clear in 32-77 ms and land within ±7 ms by `currentTime`;
  switches apply in 240-330 ms.
- **Loopback** (WASAPI loopback of the default output, analysed against the clip's own
  previews; tooling kept out of the repo in `C:/tmp/loopback`, Python
  `numpy` + `soundcard`):
  - Steady-window correlation passes the 0.85 gate; the lowest window was 0.857.
  - After a scrub, old-position audio never outlasts the first 50 ms chunk, which is the
    device-buffered audio when the mute lands; then silence, then the new position.
  - Lip-sync relative to native direct playback stays within -52..+24 ms across scrubs,
    switches and resume, measured against `currentTime` and against presented frames
    (`requestVideoFrameCallback`; the two references differ by up to ~36 ms).
- Dain's listening check passed ("pretty seamless").

Sharp edges and follow-ups:

- **Clock correction.** A cold or re-seeked playing element's clock is wall-clock
  interpolated, then corrected by output latency about 60 ms later (traced +14 ms, then
  -27 ms). Pending evidence is therefore slightly optimistic. A settle window was
  prototyped (-12 ms, but about 1 s per switch) and reverted pending loopback ground truth.
- **Muting the video moves its clock.** The switch from direct playback into sidecars lands
  about -50 ms by `currentTime` (-16 to -40 ms by presented frames). Traced cause: the
  promotion mutes the video. Chromium then stops timing it by its audio renderer, which
  compensates for output latency, so `video.currentTime` jumps ~30 ms ahead of the wall
  clock while presented frames (`requestVideoFrameCallback`) do not move. The prepared set
  aligned to the pre-mute clock, so it lands ~30 ms behind and stays under `DRIFT_TRIGGER`.
  `volume = 0` jumps the clock the same way; unmuting reverts only partly, and a seek
  restores the original basis.
  Accepted (Neon concurred): 16-40 ms late against frames is far below late-audio
  detectability. Every mute-based fix adds a 50-300 ms audible dropout. A high-latency
  output (Bluetooth) would exceed the 0.10 s trigger and be re-aligned anyway.
  A playbackRate nudge closed only 7 of 30 ms. If it is ever revisited, the preferred fix
  is pre-compensation: measure the jump on the first direct-to-sidecars mute (#303).
- **Payload field name.** Every event's `sidecars` field is the live samples, so payloads
  must not reuse that name (`prepareFinished` carries `files`).
- **Not driven by automation:** hide-to-tray/restore, cancelling a switch, and Play during
  a switch are covered by properties only.

## Checkpoint (2026-11-28): Nightly 1.0.12 published

Published [Nightly 1.0.12](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
from `develop` commit `8448e964fa4c91ff4f97c45c06ef710c39d2b78f` (PR #297), with
immutable tag `nightly-v1.0.12`. It ships PRs #266 (automatic recording stays armed
when a game's recorder ends), #267/#268 (reqwest/Opus policy renewal, Opus fork
rebase), #269 and #296 (RustSec advisories through November 2026), #285 (FFmpeg
blocked by Windows App Control), #286 (standalone WebView2 deployment, including
failing an unattended icacls grant instead of prompting), #293 (League player
summary under Streamer Mode) and #294 (Steam prompt ignores tool overlays and stays
open while its game runs). Cargo, Cargo.lock and Tauri agree.

Standalone WebView2 moved to Fixed Version 158.0.4370.45 (Edge Stable 158 Update 1,
November 25; 157 has left Stable). Its x64 CAB is 438,192,275 bytes (up from
310,954,844 for 157; the release notes don't explain the growth) with SHA-256
`a7d41bc8b51f5594130113c8e218742a2762fbc74c4ee4c2a4e59b9ec172aff5` and a valid
Microsoft signature; both runtime preflights passed. Review window: 2026-11-28 to
2026-12-28. On the staged runtime (`Edg/158.0.4370.45`) the HEVC/AV1 probes returned
`probably`, and 60-frame H.264/Opus, HEVC and AV1 clips each decoded all 60 frames
through `ended` in a fresh tab of the running app. Workspace tests and fresh-cache
warning-denied Clippy passed.

[Nightly Release run 46120685758](https://github.com/Clipline-CC/clipline/actions/runs/46120685758)
passed build, protected artifact-only signing (approved after reviewing the five
unsigned files: both installers at 1.0.12, manifests with empty signatures and
`nightly` URLs, notes naming the release commit) and publication with its
public-download byte comparison. The rolling release targets the exact commit above
with seven assets. Independent public downloads are byte-identical to the reviewed
unsigned installers, and both manifests' minisign signatures (prehashed `ED`, key ID
matching) and trusted comments verify under the committed public key; the `.sig`
assets match the manifests. Regular installer: 10,304,851 bytes; standalone:
381,631,140 bytes (285,157,391 in 1.0.11, driven by the larger runtime).

## Checkpoint (2026-11-18): standalone WebView2 deployment fixes

Branch `fix/standalone-webview2-deployment`, based on PR #285. Plan:
`docs/superpowers/plans/2026-11-18-standalone-webview2-deployment.md`.

- **Short runtime folder.** The standalone runtime now deploys flat to
  `<install dir>\wv2`. Tauri uses `webviewInstallMode.path` both as the
  build-time source folder and as the runtime folder relative to the exe, so
  `scripts/stage-webview2-runtime.ps1` stages the CAB's versioned root into
  `apps/clipline-app/wv2`. The verifier's `-RequirePayload` checks
  `msedgewebview2.exe`'s file version against the manifest, since the folder
  name no longer carries it. The path-length GPU crash below now starts at
  install directories of 164 characters instead of 96.
- **Windows 10 AppContainer grant.** `tauri.standalone.conf.json` compiles
  `windows/hooks-standalone.nsh`, which defines `CLIPLINE_STANDALONE_WEBVIEW2`
  and includes the shared `windows/hooks.nsh`. Postinstall (fresh, `/UPDATE`
  and reinstall) runs `$SYSDIR\icacls.exe <dir>\wv2 /grant
  *S-1-15-2-2:(OI)(CI)(RX) *S-1-15-2-1:(OI)(CI)(RX)` and checks the exit code.
  On Windows 10 a failure offers Retry/Cancel and then aborts the install
  (silent: exit code 2); on Windows 11, which Microsoft says is unaffected, it
  only logs. Volumes without persistent ACLs are skipped.
- **No orphaned runtimes.** Tauri's `/UPDATE` install never runs the old
  uninstaller and never deletes dropped resources. The standalone preinstall
  closes Clipline and empties `wv2`; both variants' postinstall removes the
  legacy `webview2-fixed` folder; the regular variant also removes a `wv2` left
  by a standalone install it replaced; the uninstaller removes both.

Sharp edge: NSIS 3.11's `RMDir /r` follows a junction **inside** the tree and
deletes the target's files (reproduced in the hook harness). The hooks
therefore walk the tree themselves (`CliplineRemoveTree`) and only unlink
reparse points. Don't reintroduce `RMDir /r` in `hooks.nsh`.

Verification on the dev machine (Windows 11, RX 6700 XT), with throwaway
installers built from this branch with product `ClipTest`, identifier
`io.clipline.installtest` and binary `cliptest-app.exe`, so the real install
was untouched (Windows Sandbox is not enabled here):

- Update from the old layout with the updater's `/P /UPDATE`: legacy folder
  removed; `wv2` lists ALL APPLICATION PACKAGES and ALL RESTRICTED APPLICATION
  PACKAGES `(OI)(CI)(RX)`, inherited `(I)(RX)` by files; the install directory
  itself is unchanged. Same for a fresh install.
- A 110-character install directory: the old layout (182-character runtime
  folder) ran with `video_decode=disabled_software` and failed HEVC; after the
  update the same directory played HEVC, 1080p60 HEVC+Opus, H.264/Opus and AV1
  to `ended`. Fresh installs into 163 characters pass and 164 fail, matching
  the 168-character runtime-folder limit.
- Same-version reinstall while the app ran: preinstall closed it, removed a
  planted stale file from `wv2`, reinstalled and re-granted. Uninstall left no
  install directory.
- A standalone NSIS harness (`C:\tmp\wv2-hooks-harness`) covered the Windows
  10 failure path (forced via `AtLeastWin11`), junction safety, regular
  variant behaviour and read-only files.

Not verified: a real Windows 10 machine (the grant's purpose), FAT32/exFAT
installs, and the interactive Retry/Cancel dialog. The smoke harness kills the
app if `frontend_ready` has not arrived 4.3 s after the readiness watchdog
arms, so a broken test frontend cannot pop the WebView2 repair dialog.

## Checkpoint (2026-11-18): WebView2 157 review and quinn-udp advisory

Both checks were failing on `develop` too, and they blocked PR #285. The
Fixed Version review expired on 2026-11-06, which broke
`repository_security` on every branch. The Dependency security workflow had
been failing on `main` since its 2026-11-17 scheduled run.

RUSTSEC-2026-0538: `quinn-udp` 0.5.14 can spin its receive loop after a
truncated datagram. It is in `Cargo.lock` only through reqwest's optional
QUIC path and is not compiled, but cargo-audit scans the lockfile. It moved to
0.5.16, and only that entry changed. A plain `cargo update -p quinn-udp`
re-resolves the crate's wide `windows-sys`/`socket2` ranges and downgrades
unrelated crates to `windows-sys` 0.52. Don't accept that diff.
`.cargo/audit.toml` still has `ignore = []`.

Standalone WebView2 moved from Fixed Version 154.0.4258.62 to 157.0.4341.60
(Edge Stable Update 3, November 13). 154 was six Stable security releases
behind, including the fix for in-the-wild CVE-2026-125350 (157.0.4341.46+).
The x64 CAB is 310,954,844 bytes with SHA-256
`1bad3df802a4c21f6b271cf3cd640912056291e3915b86fa7577a18899f761b9`. The CAB
and every staged `.exe`/`.dll` carry valid Microsoft signatures, and both
runtime preflights passed. Review window: 2026-11-18 to 2026-12-18. Microsoft's
security notes said on 2026-11-17 that another Chromium security fix is in
progress. Re-review when that Fixed Version appears.

Sharp edge: the length of the Fixed Version runtime path decides whether the
GPU works. Fixed 157 decodes HEVC, and so does 154. On the dev machine (AMD RX
6700 XT, driver 32.0.21045.16010), the sandboxed GPU process crashes at startup
with `0xC0000409` once the path to `msedgewebview2.exe` reaches 187 characters,
which is a runtime folder of 168 or more. Chromium then falls back to
`--use-gl=disabled`. H.264 and AV1 still decode in software, but Chromium has no
software HEVC decoder. HEVC therefore reports `""` and fails with
`DEMUXER_ERROR_NO_SUPPORTED_STREAMS`, and every GPU feature reads
`disabled_software`. The same files work at a folder length of 167 and fail at
168, for both 154 and 157. The crash needs the long path, the GPU sandbox and the
AMD hardware driver together (`--disable-gpu-sandbox` or WARP avoids it). The
default standalone install at `%LOCALAPPDATA%\Clipline\webview2-fixed\…` is far
below the limit, and HEVC, 1080p60 HEVC+Opus, H.264/Opus and AV1 all play there.
A deep custom install directory (about 95+ characters) loses HEVC and all GPU
acceleration. Run standalone smokes from a short path such as
`%LOCALAPPDATA%\<name>`. A first 157 smoke ran from a 178-character worktree
path and wrongly concluded that 157 had dropped HEVC. Diagnostic harness and
logs: ignored `target/wv2-hevc-diag/` in the PR #285 worktree.

Sharp edge: CI's `stable` toolchain is now Rust 1.100. Its `needless_bool`
lint failed Ubuntu Clippy on `clipline-storage`'s reparse-point check, which
became an `if`/`false` pair once the `#[cfg(windows)]` block compiled out. The
check is now split into cfg-gated helpers. A local `stable` older than CI won't
catch new lints, so run `cargo +<CI version> clippy` before trusting a local pass.

## Checkpoint (2026-10-25): Opus fork moved to shiguredo_opus 2026.4.0

The controlled fork in `third-party/shiguredo_opus` now matches the published
2026.4.0 crate except `build.rs`. Upstream fixed the Windows `opus.lib` name,
so that patch is gone. The fork still pins per-target archive hashes and
retries release downloads. Ubuntu 26.04 x86_64 is pinned too, so the move of
`ubuntu-latest` to 26.04 won't break the build. Each digest matched both
GitHub's upload-time asset digest and upstream's `.sha256`; upstream publishes
no attestations. The library API is unchanged. The build dependencies moved to
bindgen 0.73 and cc 1.10; bindgen 0.72 remains only through macOS-only
`coreaudio-sys`. Workspace tests (1,732, device tests included) and
fresh-cache Clippy passed.

Sharp edge: `a_full_session_resized_during_startup_is_replaced_at_the_new_size`
has a 20 s start-up deadline. It times out when another recorder is busy on the
GPU, such as an installed Clipline recording, or right after a full test run.
Alone it takes about 18 s on `develop` and on this branch.

## Checkpoint (2026-10-25): October RustSec advisories cleared

The advisory database update of 2026-10-24 flagged 15 vulnerabilities in
`Cargo.lock`. The TLS stack (`rustls` 0.23.46, `rustls-webpki` 0.103.16,
`webpki-roots` / `webpki-root-certs` 1.0.11) and `quinn-proto` 0.11.19 moved
with a lockfile update. `zip` 4.6.1 (extraction advisories, fixed only in 9)
had two users. Clipline's own use moved to `zip` 9. `tauri-plugin-updater` is
now built without its default `zip` feature: that feature only unpacks
zip-wrapped updates, and Clipline ships the NSIS setup.exe. The FFmpeg
installer never called `extract()`. With `zip` 9 it still unpacks the pinned
BtbN 8.1.2 archive with every allowlisted hash matching.

`repository_security::locked_dependencies_avoid_known_vulnerable_releases`
holds each crate at the highest patched release across its advisories
(`quinn-proto` needs 0.11.18 for 0338 and 0340) and rejects prereleases of
those crates, so these can't quietly come back. `.cargo/audit.toml` still
has `ignore = []`.

## Checkpoint (2026-10-25): Game exits no longer turn automatic recording off

On 1.0.11 Clipline recorded three League games, then silently skipped the next
four. A detected game is captured by window handle, so closing the game ends
the WGC capture and the recorder stops itself. If its `recording: false`
reached `accept_service_status` before the 500 ms detector tick planned the
restart, it was treated as a user stop and cleared `recording_desired`; every
later game was detected but never recorded. A recorder that ends on its own
while serving a detected game now keeps the intent (a manual session still
ends), and the detector's next transition decides what runs. With no game
bound, an ended recorder still stays stopped.

The trayed app used to leave no trace of this. `clipline.jsonl` now records
`recorder_ended_unrequested`, `recorder_error`, `storage_quota_blocked` and
`game_detection_changed`.

The `repository_security` dependency-exception check that failed after
2026-10-18 was fixed by renewing both policy reviews (PR #267).

## Checkpoint (2026-10-07): Nightly 1.0.11 published

Published [Nightly 1.0.11](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
from `develop` commit `a59086d8bc5841968c93a9a790eb3f94c83e26a5` (PR #233), with
immutable tag `nightly-v1.0.11`. It ships PRs #227 (League champion locks across
Neeko disguises), #229 (interrupted recordings finalized on launch), #230
(auto-delete order copy), #231 (screen-share style custom-game picker) and #232
(restart when a game resizes during startup). Cargo, Cargo.lock and Tauri agree.

Standalone WebView2 moved to Fixed Version 154.0.4258.62 (Edge Stable Update 3,
October 5: bug and security fixes). Its x64 CAB is 308,020,625 bytes with SHA-256
`e8f55a4bde27c7f82512402b56a58539b5ec8928be4e500e077b6f66c9ef4668`; the CAB and
staged `msedgewebview2.exe` carry valid Microsoft signatures, and both runtime
preflights passed. Review window: 2026-10-07 to 2026-11-06. The standalone-config
debug smoke ran on the staged runtime: HEVC/AV1 probes returned `probably`, and
H.264/Opus, HEVC and AV1 each played through `ended` with 60 frames. Workspace
tests (1,732) and warning-denied Clippy on Rust 1.98 (fresh cache) and 1.99 passed.

[Nightly Release run 37586656732](https://github.com/Clipline-CC/clipline/actions/runs/37586656732)
passed build, protected artifact-only signing (approved after reviewing the five
unsigned files, installer versions, empty manifest signatures and release commit)
and publication with its public-download byte comparison. The rolling release
targets the exact commit above with seven assets. Independent public downloads
match every GitHub size/digest, both installers are byte-identical to the
reviewed unsigned builds, and both updater manifests verify under the committed
public key. Regular installer: 10,343,841 bytes; standalone: 285,157,391 bytes.
The live `latest.json` / `latest-standalone.json` advertise 1.0.11.

Evidence: `target/nightly-1.0.11-smoke/` and `target/nightly-20261007/`.

## Checkpoint (2026-10-07): Restart recording when a game resizes during startup

On Windows 11 the encoder size comes from the first captured frame and later
frames are stretched to fill it. Abiotic Factor and Ready or Not open
fullscreen and then switch to the player's window size, so recordings were
upscaled or distorted. For stretched sources (WGC window and full display),
a size change first seen within 10 s of recording starting that holds for
1 s now ends the run: the startup full-session file is deleted, the replay
buffer dropped, and the service thread starts a fresh run at the new size
(at most 3 per recorder start, no second recovery pass). Commands queued at
that moment apply to the old recording first, and a full session started or
stopped during startup keeps that state. Later resizes still stretch;
fitting with bars on a monitor-sized canvas (as the Windows 10 fallback does)
is the follow-up if needed.

Sharp edge: device tests that capture a window need it to keep repainting —
WGC only delivers frames on change — and must not run concurrently.

## Checkpoint (2026-10-07): Screen-share style custom-game picker

"Add Custom Game" already listed windows, but as text rows (title, exe, PID,
path). It is now a grid of window cards with a preview, the app icon, title
and exe name.

- Previews are one WGC frame per window, and only where the yellow capture
  border cannot appear: Windows 11, `GraphicsCaptureAccess` borderless access
  requested and `Allowed`, and `IsBorderRequired=false` accepted, all before
  `StartCapture` (`window_picker::start_without_border`, tested for zero
  starts on any denial). Setter success alone is not enough on Windows 11.
  Minimized windows, HDR displays, timeouts and owner changes fall back to
  the icon. Recycled handles are guarded by checking the owning PID before
  and after capture. ~50 ms per window on the dev machine.
- The list uses Alt-Tab's rule (`enumerate_pickable_windows`): tool windows
  and windows with a visible owner need `WS_EX_APPWINDOW`; windows owned by
  a hidden window stay; non-minimized windows under 64 px are dropped.
  Game detection still uses the unfiltered `enumerate_capturable_windows`.
- `window_preview` captures on one worker thread that owns the picker's D3D
  device. `extract_window_icon` is now async with COM initialised. The UI
  queue lives in DOM-free `window-picker-core.js` (boa-tested).
- New contract: every classic UI script must parse (a newline inside a
  string literal had silently removed all of `settings-ffmpeg-games.js`).
- GPT-6.1 Sol reviewed the plan; see
  `docs/superpowers/plans/2026-10-07-window-picker-previews.md`.

## Checkpoint (2026-10-06): Interrupted recordings are finalized on launch

Five League sessions from 2026-09-30/10-01 showed a broken player. They were
recorded by dev builds that were killed mid-session, so the Hybrid MP4 writer
never ran `finalize()`. Startup recovery then only renamed `.mp4.recording` to
`.mp4`, publishing fragmented files with an empty index. WebView2 has to walk
every fragment through the asset protocol to open one: 838 range requests and
858 MB read for a 432 MB file, versus 2–3 requests once finalized. The media
was intact.

- `clipline-mp4` `finalize_interrupted_recording[_file]` rebuilds the writer's
  state from disk and runs the same `finalize()`, byte-identical to a clean
  stop for the complete fragments. Track configs must re-encode to the exact
  init moov and every complete moof to its bytes on disk. Only crash
  artifacts are cut (torn moof, an interrupted finalize's moov, zero fill);
  anything else is `InvalidData` with no writes. It also recovers a flipped
  header whose moov never landed. On Windows the file is opened with
  deny-write sharing, so a live writer is refused.
- `clipline-storage` recovery takes the finalizer as a callback (no codec
  dependency). It finalizes owned `.recording` files before publishing them,
  repairs owned `.mp4` files that earlier builds published unfinished, and
  leaves anything that can't be finalized exactly as found and reported.
- The app runs recovery at the start of the setup hook rather than when the
  recorder first starts (games-only mode waited for a game). On the dev
  machine it repaired six sessions in under a second, including a 2026-09-18
  one nobody had noticed. Packet counts match the originals.
- GPT-6.1 Sol reviewed the plan; see
  `docs/superpowers/plans/2026-10-06-finalize-interrupted-recordings.md`.

Sharp edge: killing `clipline-app.exe` mid-session (e.g. before a rebuild)
still leaves an unfinalized recording; it is now repaired on the next launch.
The recorder's own `finalize()` has no durability barrier, so a power loss
can lose unsynced payload; recovery is best effort for those bytes.

## Checkpoint (2026-10-01): Nightly 1.0.10 published

Published [Nightly 1.0.10](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
from `develop` commit `fbdd69aae30e52ec772bc44800b7a9ebeb4f33ff` (PR #222),
with immutable tag `nightly-v1.0.10`. This includes PRs #216–#220: security remediation, the twelve
bug-hunt fixes, MP4/process-query performance work, player metadata/marker menus,
and the accepted trim-handle edge scrolling. Cargo, Cargo.lock and Tauri agree.

Microsoft's Fixed Version selector still offers 154.0.4258.48 and the same x64
CAB URL. Its pinned size/SHA-256 verified during staging; both runtime preflights
passed. Review dates are 2026-10-01 through 2026-10-31. Workspace tests report
1,671 passing checks, and fresh-app-cache warning-denied workspace Clippy passes.
The standalone-config debug harness at the 1.0.9 source checkpoint used the
staged Fixed Version executable:
H.264/Opus, HEVC and AV1 each played through ended with 60 frames, matching the
HEVC/AV1 `probably` capability probes. Capture/player code is unchanged; this
follow-up changes release workflows, their security regression and release metadata/docs.

Nightly 1.0.9 run `36826589986` built both installers, but the protected signer
received an empty key in two attempts; no release was published. The verified
existing local key still matches committed updater trust. Explicit named routing
at both release calls and optional callee declarations enable environment-secret
resolution without broad inheritance or repository-level keys. Quoting the
password argument also fixes a reproduced CLI failure when the password is unset.
The security regression failed before the routing fix. Keep `nightly-v1.0.9`
immutable; source changes require the next patch version.

[Nightly Release run 36831482159](https://github.com/Clipline-CC/clipline/actions/runs/36831482159)
passed build, protected artifact-only signing and publication, including its
public-download byte comparison. The rolling release targets the exact commit
above and exposes seven assets. Local public downloads match every GitHub asset
digest and both reviewed unsigned installer hashes. The signature in each updater
manifest verifies over its corresponding public installer under the committed
public key; sidecar signatures also agree. This remotely confirms the routing and
empty-password fixes. Ubuntu/Windows PR CI and review were green before merging.
Local evidence is under ignored `target/nightly-20261001/`, including the
1.0.10 unsigned/public hashes and verification helpers. The normal 1.0.10 app is open.

## Checkpoint (2026-10-01): Trim-handle edge scrolling

`feat/timeline-trim-edge-pan` starts at `develop` merge `1ff7abba`.
In Clip mode, dragging either trim handle near/beyond the edge of a zoomed timeline
scrolls that window and keeps updating the handle/playhead under the pointer.
The 32px edge zones ease up to half a visible window per second; elapsed time is
capped at 50ms per frame to avoid jumps after stalls. The zoom level, existing
snapping/Alt bypass and minimum trim length remain in effect. Clip bounds and the
opposite handle stop scrolling. Moving back inside stops it; returning restarts it.
Scrolling arms only after more than 4px of horizontal movement, so a press or small
jitter at an edge does not move the view. Snap targets do not stop scrolling; Alt
press/release updates snapping immediately even while the pointer stays still.
An animation callback with zero elapsed time schedules the next frame, so a drag
cannot stall when pointer movement and its first callback share a clock tick.

One animation-frame loop runs during active edge scrolling. Pointer release,
cancel/lost capture, leaving Clip mode, opening settings/dialogs, changing/closing the clip
and background/focus loss cancel drag work. `resetZoom` is the shared teardown for
open/close/suspend paths. Cancellation does not resume playback; normal release
keeps the original playback-resumption behavior. Scrubbing and sliding do not pan.

Validation: pure math and actual pointer/animation-loop regressions failed before
implementation. 1,671 reported workspace checks pass, including the isolated
clipboard child, with two intentional ignores. Fresh `clipline-app` warning-denied
workspace Clippy passes. Review regressions cover scrolling through snap targets,
press/jitter arming, zero elapsed time, modal cancellation and stationary Alt
changes with and without a running pan loop.
Live WebView mouse/keyboard checks on a real clip cover both stationary edge holds,
center/restart, release, press/jitter, snapping/Alt and fully zoomed-out bounds. Temporary
selections stayed in memory; no clip was exported or sidecar changed. Evidence is
in ignored `target/trim-edge-pan-*` logs/scripts/screenshots.

Manual acceptance: enter Clip mode on a longer recording, drag either handle to
its timeline edge and keep holding, move back inside to stop scrolling, then
release at the desired point. Check snapping and hold Alt for precise adjustment.

## Checkpoint (2026-10-01): Player header and marker filters

`feat/player-metadata-marker-filters` starts at `develop` merge `a3885f12`.
League champion/spells/KDA/items now use the existing metadata renderer in the
player header beside the title/file details. The header wraps without reserving
the former metadata row below the video.

The timeline's Markers menu has native category checkboxes plus an eye button
for hide/show all and a bookmark button for bookmarks-only/all. Pressed styling,
accessible toggle states and action tooltips follow selection; the eye is crossed
out when no markers are visible. Selection stays across clip switches within the current webview;
a new webview starts with all markers visible. Category defaults and overrides apply
after existing game-review settings/bookmark merging. Pins, counts, marker/edit jumps
and snapping share the player-only accessor; gallery counts, event rails and saved
sidecars keep their existing behavior. Hidden categories remain selectable, checkbox
focus survives repainting, and Escape/outside clicks/review teardown dismiss the menu.
Audio tracks uses the same bounded popup and narrow summary hitbox. Native details
grouping keeps only one popup open; both use the same keyboard/dismissal behavior.
Audio checkboxes also retain focus during repaint, with callbacks refreshed for
current clip/track metadata; review/upload selection and persistence stay intact.
After dismissal, the focused summary keeps native activation keys while other
player shortcuts resume; a second Escape can close review.

Validation: regression tests failed before implementation; 1,669 reported workspace
test checks pass (including the isolated clipboard child), with two intentional
ignores. Warning-denied workspace Clippy passes after cleaning `clipline-app`.
Live WebView checks cover League/osu!, 1200px and the supported 960px minimum layout,
filter toggles, all-hidden restoration, keyboard Space/Escape and pin dismissal.
Bookmarks-only uses temporary in-memory bookmarks; no recording/sidecar was edited.
Native Computer Use was unavailable, so layout inspection used WebView screenshots
and viewport emulation. Logs/screenshots remain in ignored `target/player-*` artifacts.

Manual acceptance: open a League clip and check the header; expand Markers, toggle
categories or the bookmark icon, then use Previous/Next marker; toggle the eye off/on.
Open Audio tracks and use Space on a focused checkbox; Escape returns to its summary.
Try another clip, switch between menus and narrow the window to check the layout.

## Checkpoint (2026-09-30): Performance first pass

`perf/mp4-batching-process-query-reuse` starts at merged bug-hunt commit
`1ea5f854` and implements the two opportunities selected by the user for a new
PR into `develop`. [Measurements and coverage](docs/audits/2026-09-30-performance-first-pass.md)
record the real-file comparison and its limits.

The shared MP4 fragment helper batches writes through a temporary 256 KiB
standard-library buffer and explicitly flushes before advancing bookkeeping.
Replay, full-session and trim callers benefit without API or byte-format changes.
Local synthetic 30-second files with 1/2/17 audio tracks remain byte-identical
and use approximately 95–99% fewer file writes; these are not gameplay FPS claims.
Window enumeration reuses executable paths, including failed queries, by PID
within one scan and lazily allocates one UTF-16 path buffer. Every new scan starts
fresh; title/visibility/ordering and immediate process-handle closure are preserved.

Local gates: 1,664 workspace tests pass, plus the separate native clipboard child
invocation, with two intentional ignores. Warning-denied workspace Clippy passes
after cleaning `clipline-mp4` and `clipline-capture`. Logs and benchmark artifacts
remain in ignored `target/performance-first-pass/`. Manual acceptance: save a replay
with multiple audio tracks and check playback/seeking; finish and play a full-session
recording; open the running-game picker and verify multiple windows still show the
correct executable/title. Larger performance opportunities remain separate work.

## Checkpoint (2026-09-30): Repository bug-hunt remediation

[`PR #217`](https://github.com/Clipline-CC/clipline/pull/217) into `develop`
(`fix/repository-bug-hunt-2026-09-30`) covers all twelve findings supplied from the
audit of `e8076200`, starting from merged security PR #216 (`2faf33e3`). The
[per-finding ledger](docs/audits/2026-09-30-repository-bug-hunt-remediation.md)
records changes, deterministic regressions, and practical limits. BH-09 and BH-11
were already fixed on develop; additional regressions preserve those fixes.

Upload originals remain leased through preparation and remote verification;
account ownership and captured status records are checked under the existing save
lock before completion mutations. A command owns each account/clip until processing
and cleanup finish, and refreshes settings after acquiring ownership. Concurrent
exports own reserved pending/final paths; recovery and full Library scans share
their publication lock. Account switches clear obsolete upload status without
erasing a newer status. Sparse audio timestamps preserve gaps through every segment consumer.
WGC reports invalid fixed regions, obsolete recorder roots cannot replace the
current library root, League policy changes refresh their verdict, and stale osu!
workers cannot resurrect deleted/renamed sessions. File copy replaces old formats
in the clipboard. No new dependency, schema, updater trust, or release change.

Local gates: 1,661 workspace tests pass, with two intentional ignores and one
additional isolated-child invocation for the native clipboard regression.
Warning-denied workspace Clippy passes with fresh caches for changed crates.
Windows CI exposed existing cadence assertions that assumed no scheduler stalls;
tests now inject missed slots, assert the cadence grid, and measure call time for
the retry deadline's lower bound. A forced zero-timeout mutation fails that check.
Evidence: ignored `target/bug-hunt-workspace-{tests,clippy}.log`. Ubuntu/Windows CI
and PR review are tracked in PR #217. Manual acceptance: export
two different play ranges concurrently; copy a file after a cloud link; toggle
League categories during the same match; confirm selected-audio uploads preserve
their originals while processing and account switches reject old completions.

## Checkpoint (2026-09-30): Security scan remediation

`fix/security-scan-2026-09-30` addresses the supplied release, IPC, media/data-loss,
parser, transport, subprocess, and UI findings. The per-finding ledger and practical
limits are in [docs/security-scan-remediation.md](docs/security-scan-remediation.md).
The usual unticked plan was committed before implementation. No release is published.

The production signing key is now only an environment secret in `release-signing`;
the repository secret is deleted. That environment requires dain98's approval,
disallows admin bypass, and permits only versioned release tags. GitHub-hosted
artifact-only signing uses a pinned CLI, with no source checkout/build/cache.
Benchmarks receive no secrets and smoke-test their generated throwaway key.
Both release branches refuse deletion/force-push; develop requires a PR and green
Ubuntu/Windows checks. Version-tag creation is maintainer-only and tags are immutable.
Secret scanning and push protection are enabled. The release runbook now uses a
metadata PR and an explicit signing approval.

The exposed updater key still needs an old-key-signed bridge release for both channels
before rotation. Its public key is unchanged, preserving installed-client trust.
Organization 2FA enforcement remains pending until `zipknicks` enables 2FA, as requested.
Merge this branch before another release because the old workflows no longer have
a repository signing secret.

The Cloud SDK redaction fix is isolated from the existing dirty local Cloud checkout:
[Cloud PR #67](https://github.com/Clipline-CC/clipline-cloud/pull/67), pinned at
`c974427e6cb9a8dffeb66b7f78179937a8e2723f`. Its tests and warning-denied Clippy pass;
serde wire formats remain unchanged.

Local validation: workspace tests pass (1620 tests, two intentional ignores);
fresh-cache warning-denied workspace Clippy
passes. Actionlint and 39 workflow PowerShell bodies pass. Both actual signing script
bodies pass with throwaway Nightly/Stable assets, and independent minisign verification
checks all four manifest signatures. Evidence remains in ignored `target/security-*`
and `target/signing-test-*` paths. The patched app loaded and recreated its UI successfully;
live IPC checks rejected an unpicked replay-cache path and a UNC path without changing
settings, and refused external navigation. Evidence: `target/security-app-smoke-result.json`.
[PR #216](https://github.com/Clipline-CC/clipline/pull/216) tracks Ubuntu/Windows CI and
RustSec. The first Windows run caught a configured-root alias regression in pending osu!
enrichment discovery; the fix retains the trusted configured spelling before canonical
identity checks, with a regression that failed before the fix and now passes.
Automated review reproduced both a leased-compilation rejection and a late commit
failure that deleted compilation bytes before restoring the prior order. Group mutations
preflight every compilation upload identity before deletion or metadata writes. Reorder
commits the journal before best-effort cleanup; a rejected reorder preserves compilation
bytes and sidecars, while cleanup failures retain the committed order. Same-order cleanup
uses the same success contract. Retained stale exports remain ordinary Library items;
the existing fingerprint check excludes them from current-group Copy/Upload. Windows
regressions exercise a later hard-link lease, the actual final rename failure, an external
sharing hold, and cleanup retry. FFmpeg discovery no longer hashes twice for its version probe; each launch
still verifies its executable/DLL tree. A local continuity signature independently
verified the existing private key against the unchanged updater public key.

## Checkpoint (2026-09-30): Nightly 1.0.8 published

PR #215 (Steam launch prompt, rail build badge, legacy timeline editor removal,
Greptile fixes) merged to develop as `3bd74868`; its head `bfc38345` passed Ubuntu
and Windows CI and Greptile's re-review (5/5, no findings). Release commit
`43bcf7063b0d86fc353623fd78dcb266baebbbd6` is on develop and tagged
`nightly-v1.0.8`. [Nightly Release run 36678794566](https://github.com/Clipline-CC/clipline/actions/runs/36678794566)
passed tests, Clippy, both installer builds, signing, manifests, promotion and
public byte verification. The rolling [Nightly release](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
and rolling tag target the release commit with exactly seven 1.0.8 assets; both
public updater manifests report 1.0.8. An independent download matched every
asset size/SHA-256, and both manifest signatures verified the installers under
the committed updater key. Regular installer: 10,250,155 bytes; standalone:
284,787,108 bytes.

WebView2 stays at 154.0.4258.48 (still Microsoft's newest Fixed Version; review
dated 2026-09-30, due 2026-10-30). Before tagging: both runtime preflights,
workspace tests on fresh app/capture artifacts, and warning-denied Clippy passed;
the standalone-config harness played H.264/Opus, HEVC and AV1 through ended on the
fixed runtime with probes matching playback. Evidence:
`target/nightly-1.0.8-smoke/` and `target/nightly-1.0.8-verification/`.

## Checkpoint (2026-09-30): Steam launches ask first; rail build badge

Testing 1.0.7 showed the Steam fallback recorded unlisted games silently, and the
"Always add" offer lived in the player footer (hidden in Library view), so users
could neither see it nor decline a game. `feat/steam-game-prompt` replaces it:

- **Pending prompt, not capture:** `RuntimeState::take_steam_prompt` (new
  `app/steam_prompt.rs`) pulls a `DiscoveredSteam` detection out before
  `plan_detection_transition`, so it never becomes `active_game`. A new prompt
  emits `steam-game-prompt` and calls `open_main_window` on the main thread; the
  frontend also queries `steam_game_prompt` on boot for tray-rebuilt windows.
- **Add** (`add_prompted_steam_game`) saves an enabled custom rule from the pending
  game; the next tick detects it as `Custom` and starts capture normally.
  `same_discovered_steam_custom_capture` and `add_custom_game_with` are gone.
- **Ignore** (`ignore_prompted_steam_game`) skips `(app_id, process_id)` for the
  session, or with "Never ask again" persists `games.ignored_steam_games`
  (backend-owned via `preserve_backend_owned_settings_fields`; Settings > Games
  lists them with Ask Again → `unignore_steam_game`). Detection filters ignored
  apps in `find_best_steam_match`.
- The prompt filter re-checks live settings, so a detector tick that started
  before Add/Ignore landed cannot reopen it.
- Prompt state is `RuntimeInner::steam_prompt: SteamPromptState`. Every event and
  the `steam_game_prompt` query carry `{ revision, prompt }`; the frontend drops
  snapshots older than the last one it applied, so late events and the boot query
  never close a newer dialog. Add/Ignore only clear their own target. Session
  skips are passed into `games::detect_active_game` so an ignored launch cannot
  hide another Steam game. A failed Add/Ignore re-queries and keeps the dialog
  open with the error inside it (Greptile review on PR #215).
- Rail badge above the profile: `v<version>` plus a moon when the baked build
  channel is Nightly (dev builds included), from `frontend_ready`'s `build`.
  SVG elements have no reflecting `hidden` property — use `toggleAttribute`.

- **Legacy timeline editor removed** (same branch): the `legacy_timeline_editor`
  setting, the nav row (whole-clip overview navigator, zoom buttons, snap toggle),
  the `S` snap shortcut and `PlayerCore.setViewEdge`. Snapping stays always on
  (Alt bypasses); keyboard zoom works in Clip mode. Old settings files with the
  key still load and drop it on the next save. The `.deck.simple-timeline` class
  is gone; trim-mode CSS keys on `.deck:not(.simple-trim-active)`.

Not yet verified against a live Steam launch on this branch; unit tests cover the
prompt state machine and the dialog was checked visually via CDP.

## Checkpoint (2026-09-30): Nightly 1.0.7 published

PR #211's Windows 10 fullscreen capture fallback and PR #183's Steam launch
detection shipped together. Both merged feature heads passed Ubuntu and Windows
CI; the latest develop merge matched PR #183's CI-green tree. The release-only
diff contains version metadata, reviewed runtime pins and the release plan.
Develop pushes do not trigger PR CI; local gates and the tag-triggered release
gates passed rather than treating absent develop checks as green.

Release commit `98ecb022db3db716ec1f244f9213b9479c0201ee` is on develop and tagged
`nightly-v1.0.7`. [Nightly Release run 36670119290](https://github.com/Clipline-CC/clipline/actions/runs/36670119290)
passed workspace tests, warning-denied Clippy, both installer builds, signing,
updater manifests, transactional promotion and public byte verification. The
rolling [Nightly release](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
and rolling tag target that exact release commit and expose exactly seven 1.0.7
assets. Both anonymous updater manifest URLs report 1.0.7. Independent downloads
matched every GitHub asset size/SHA-256, and the signatures embedded in both
manifests verified the downloaded installers under the committed updater key.
Regular installer: 10,234,773 bytes; standalone: 284,741,728 bytes.

Standalone WebView2 is now 154.0.4258.48, reviewed September 30 through October
30. Its exact CAB is 307,904,013 bytes with SHA-256
`e2356456a8f02e606a731cd7646a604ed3676a9e392bd867b0207a8c3dc2d4f4`; the
staged executable has a valid Microsoft signature. Both local runtime payload
preflights, workspace tests after cleaning changed-crate artifacts, and
warning-denied workspace Clippy passed. A standalone-config debug check used
the fixed-runtime executable and played H.264/Opus, HEVC and AV1 through ended
with 60 frames each; the product's HEVC/AV1 probes returned `probably`, matching
playback. The temporary harness remained under ignored `target/` paths. The
normal app was rebuilt, opened and logged frontend readiness successfully.

Evidence: `target/nightly-1.0.7-smoke/` and
`target/nightly-1.0.7-verification/` (public downloads, hashes, signature check,
workflow logs and detailed GitHub release notes). The release workflow missed
the main-scoped Rust cache; tests compiled in 5m 07s, regular release compilation
in 5m 37s, and standalone compilation in 1m 46s before installer packaging.

## Checkpoint (2026-09-28): PR #183 Steam launch detection taken over

PR #183 (`noble-unicorn`) had sat since early September with conflicts and five
unanswered bot findings. It now merges `develop`: the `app.rs`, `library.rs` and
`game_discovery` test changes moved into the split submodules. The takeover review
found ten issues; the fixes:

- **Default:** `auto_detect_steam_launches` follows `pause_when_no_game` when absent
  from settings, is off for new installs, and is checked when the user turns
  games-only on in Settings. Any Steam-installed app counts as a
  game, so on by default it replaced desktop recorders' capture with tools like OBS.
- **Always add** saves through `RuntimeState::add_custom_game_with` (like the cloud
  and osu! updates), not `save_settings`, so it no longer restarts the recorder and
  wipes the replay buffer. The UI merges only the returned rule, keeping unsaved
  Settings edits. Offers are keyed by `steam_app_id` (new on `game-detection`), and
  clearing an offer no longer removes another feature's deck action.
- **Sticky detection:** the Steam app being captured keeps the capture while its
  window is open; z-order only breaks ties. Alt-tabbing between two Steam apps used
  to restart the recorder on every switch.
- **Rescans:** any unmatched `steamapps\common` window counts, so libraries added
  later are found; the 10-minute backoff only applies to misses already seen at the
  last rescan. `common_roots` and `is_steam_rooted` are gone.
- The live-scan test self-skips without a Steam install; the Steam checkbox feeds
  the detection status and is disabled while master auto-detect is off.

`97b94f0` (apt mirror redirect in `ci.yml`) is unrelated and rides along from the
original PR. This machine has no Steam install, so Steam detection itself is not
live-tested here. Plan: `docs/superpowers/plans/2026-08-17-auto-detect-steam-launches.md`.

## Checkpoint (2026-09-25): Windows 10 fullscreen capture fallback

Settings > Capture now offers Automatic (recommended), Windows Graphics
Capture, and Fallback mode. Automatic uses WGC on Windows 11 and Fallback on
Windows 10. Fallback uses WGC for an ordinary selected game window, Desktop
Duplication while that window's client area fills its monitor, and Desktop
Duplication for full-display/region targets. Saved `wgc` stays WGC and saved
`desktop_duplication` loads as Fallback.

The fullscreen switch releases WGC before opening Desktop Duplication and
rechecks the window and monitor after frame acquisition. It inserts black
transition frames so a previous desktop frame is not repeated after focus or
geometry changes. Both sources share the recording's D3D device and clock.
Windowed games on Windows 10 still show WGC's yellow border; fullscreen
Desktop Duplication captures the entire monitor, including overlays, and may
omit a hardware cursor.

PR #211 review follow-ups, all in the same PR:
- **Unsupported monitors.** Desktop Duplication reports rotated and cross-GPU
  monitors as `CaptureError::Unsupported`. Automatic on Windows 10 retries such
  a display/region target with WGC; explicit Fallback mode does not. In the
  switcher, an Unsupported monitor keeps the game on WGC for the rest of the
  recording. Other duplication failures keep the 5 s retry budget.
- **Cover guard.** Instead of checking focus, each poll walks the top-level
  windows stacked above the game (`GW_HWNDPREV`, capped at 4096, deeper fails
  closed) and forces black when another process's shown window reaches the
  game's monitor. Ignored: the game's own windows, hidden/minimized/DWM-cloaked
  windows, click-through layered overlays, display-affinity-excluded windows,
  and the taskbar. A second-monitor browser no longer blanks the recording;
  always-on-top and unfocused popups over the game now do. Transitions log
  `fullscreen_capture_covered` with the covering window's class and pid. On the
  dev desktop a full walk is 203 windows in 0.57 ms (debug), and only real app
  windows counted. Windows 10 toasts are not in the `EnumWindows` list at all
  (verified with a live toast), so notifications and system overlays still
  reach fullscreen recordings. Click-through overlays are recorded on purpose:
  always-present transparent layers (tao's 16x16 helpers, NVIDIA's overlay)
  would otherwise black out every session, and Windows cannot report whether a
  per-pixel-alpha layer draws anything (Greptile P1, GPT-6-Astra advisor
  agreed). The guard is best-effort; the Automatic and Fallback settings copy
  says the display is recorded whole. A cloaked game (another virtual desktop)
  counts as unavailable, and a `GetWindow` failure mid-walk (checked via
  `SetLastError`) fails closed instead of ending the walk. Follow-up: a
  first-use notice for whole-display capture.
- **Fullscreen guard.** A client that contains its monitor counts as fullscreen,
  including a few pixels of overhang, unless the overhang reaches another
  monitor.
- **Output size.** The fallback records at its monitor's size (taken when
  capture opens) with the opt-in `VideoFit::Contain` letterbox restored from
  `380a392`, set through the new `Encoder::set_video_fit`. Every other capture
  keeps stretch-to-fill. The canvas-sized black frame exists from the start, so
  a game that is fullscreen but covered at start no longer fails the
  first-frame wait.

The Windows 10 Radeon 780M mock ran windowed → borderless → windowed and
windowed → DXGI exclusive → windowed; the live probe observed WGC → black →
Desktop Duplication → black → WGC in both. The mock now accepts `--no-audio`
for hosts with no default playback endpoint.

Final live probe (2026-09-27, all follow-ups, real app on Automatic, 1280x720
PiKVM display): the registered blt mock was auto-detected and cycled windowed
(800x450) → borderless → Clipline window raised over it → borderless →
windowed → DXGI exclusive (display mode 720x480) → windowed, then F6 saved a
30 s replay. The log showed WGC → DD → `fullscreen_capture_covered`
(`Tauri Window`) → uncovered → WGC → DD → WGC, with 3–112 ms black
transitions. In the 1280x720 clip, windowed frames scale up to fill the frame,
borderless is native, the 3:2 exclusive mode is pillarboxed at x=100..1179
without stretching, and the cover period is exactly 200 black frames at 60 fps
with no Clipline UI pixels on either side (the detector flags 81% of a real
Clipline screenshot). Drive the mock with posted WM_KEYDOWN F10/F11. To gain
foreground rights, tap F24, not Alt: a lone Alt tap puts the mock in modal
menu mode and freezes rendering. Probe clips are left in `Videos\Clipline`; the
mock builds are in `C:\CliplineMockGames`. Real games, multiple monitors,
rotated monitors, and other desktops' windows are left to Nightly users. Plan:
`docs/superpowers/plans/2026-09-25-win10-fullscreen-fallback.md`.

## Checkpoint (2026-09-20): Nightly 1.0.6 published

PR #209 shipped supported multi-endpoint playback audio and removed the
experimental per-process track feature. Follow-up PR #210 preserves unavailable
source labels, retries recoverable WASAPI startup failures into the same dormant
track, and snapshots compilation selections/fingerprints atomically. Both PRs
passed Windows/Ubuntu CI and GitHub review bots before their develop merges.

Release commit `a5c0aaa0a97c951e8e60dddd92966e087260d4da` is on develop and tagged
`nightly-v1.0.6`. [Nightly Release run 35492779052](https://github.com/Clipline-CC/clipline/actions/runs/35492779052)
passed tests, warning-denied Clippy, regular/standalone builds, signing, updater
manifest generation, transactional promotion, and public byte verification. The
rolling [Nightly release](https://github.com/Clipline-CC/clipline/releases/tag/nightly)
targets that exact commit and exposes exactly seven 1.0.6 assets; public
`latest.json` reports 1.0.6.

Local prepublication checks also passed both runtime payload preflights, the full
workspace suite, and warning-denied workspace Clippy. A standalone-config debug
smoke used the staged WebView2 153.0.4234.48 executable and played H.264/Opus,
HEVC, and AV1 samples through ended with 60 presented frames each; HEVC and AV1
probe results matched playback. The smoke entrypoint/media lived only under
ignored `target/` paths and are not release assets.

## Checkpoint (2026-09-19): supported multi-endpoint playback audio

Settings > Capture now owns an ordered playback-source list instead of one
output selector. Users can add/remove up to 16 distinct Windows playback
endpoints and set recording gain per source; first-run remains one Default
output at 100%. Existing `output_device_id`/`output_volume` settings migrate to
one list entry, while an explicit empty list stays empty. Rust validates bounds,
labels, gains, duplicate endpoints, and the rule that Default must be alone.

Every configured endpoint receives a fixed `playback:N` Opus track before the
optional microphone. Explicit endpoint activation is strict: a missing device
cannot silently become Default. Missing-at-start sources encode aligned silence
and retry on the existing one-second recovery cadence; mid-session loss retains
the same track/clock behavior. Diagnostics identify individual playback tracks
without logging opaque device ids.

Review audio checkboxes now persist atomically in marker sidecars. Legacy clips
with no saved choice keep their old defaults; an empty saved list is intentional
mute. Trims preserve all source tracks and the saved choice even when game-event
markers are excluded. Normal clipboard copy and individual upload wait for the
saved choice; Shift-copy remains the explicit original/all-tracks path. Group
compilation maps only each member's selected stream indices, supplies silence for
muted members, and includes selections in its persisted fingerprint so stale
mixes are not reused.

Plan: `docs/superpowers/plans/2026-09-19-reliable-playback-audio-sources.md`.
The full workspace suite passes (681 app unit tests, 129 UI contracts, 249
capture tests, plus every workspace integration/doc test); fresh-cache
warning-denied workspace/all-target Clippy is clean. The debug app launched
successfully. Native Computer Use was unavailable for visual automation, so the
source-list layout and multi-device recording remain on the user checklist.

## Checkpoint (2026-09-19): experimental app audio tracks withdrawn

The startup-only per-process audio experiment is removed before replacing the
single output setting with supported multi-endpoint capture. Settings and first
run no longer expose Experimental app audio tracks; legacy
`split_output_by_process` JSON is ignored and is not persisted again. The app
records the selected output endpoint plus the existing optional microphone.

The native process-loopback activation, render-session discovery/grouping,
process identity recovery, public process-audio types, and the now-unused Windows
feature bindings are deleted. Endpoint loopback, microphone capture, PCM format
conversion, Opus encoding, and endpoint-loss recovery are unchanged. Generic
`process_output` marker/player/publisher behavior remains so historical clips
retain their labels and selection semantics.

Plan: `docs/superpowers/plans/2026-09-19-reliable-playback-audio-sources.md`.
The complete workspace test suite, including 250 capture tests and live local
WASAPI recovery, passes. Fresh-cache warning-denied workspace/all-target Clippy
is clean.

## Checkpoint (2026-09-19): experimental hybrid capture withdrawn

The opt-in **Experimental game capture (no border)** backend is removed.
PrintWindow worker capture, fullscreen Desktop Duplication switching, hybrid
status labels, and the PrintWindow example/CI runner are gone. Saved
`experimental_hybrid` settings load as Auto.

The shared CPU/GPU converter no longer letterboxes or pillarboxes to preserve
aspect. That path ran for Auto/WGC and every encoder, not just the experiment,
and is restored to stretch-to-fill. Named full-display selection and explicit
Desktop Duplication stay. Direct DWM research tools stay out of the recorder.

See `docs/superpowers/plans/2026-09-19-remove-experimental-hybrid.md`.

## Checkpoint (2026-09-13): Amp orb setup

Fresh Amp orbs now install stable Rust with Clippy, the native build tools, and FFmpeg through
`.agents/setup`, then fetch the locked dependency graph and prebuild all workspace test targets.
The setup also selects the reviewed Ubuntu 22.04 x86_64 Opus artifact in repository-scoped orb
login shells because the vendored build script does not identify Debian 12 directly. There are no
persistent services or resume-time authentication steps.

Validation: the cold setup completed in 2m50s, two cached runs completed in about one second each,
the no-op resume hook completed immediately, a clean login shell found Cargo, Rust, Clippy,
FFprobe, and the Opus target, and the full workspace test suite passed. Rust 1.98's new
`chunks_exact_to_as_chunks` lint currently prevents a warning-denied workspace Clippy pass in
`crates/clipline-mp4/src/trim.rs`; this setup-only change leaves that existing source code alone.

## Checkpoint (2026-09-11): PR #202 CPU conversion review revision

The user reports lower in-game FPS on Windows 11 Automatic/WGC. Audits confirm
Auto/WGC never starts the experimental PrintWindow worker or cadence waits, and
settings do not migrate users to hybrid. However, 1.0.5 also changed shared CPU/GPU
conversion, so the entire release cannot be described as isolated from existing
users. PR #201's unmerged canvas fix remains hybrid-only.

The CPU path is reached only for `EncoderBackend::MfSoftware`, not all software
encoders. The released clipping guard affected coordinate-division optimization;
do not describe the measured slowdown as just four comparisons. The reviewed
648f706 change was correct but lacked chroma-placement coverage and retained
duplicate sampling. It is superseded by safe row slices and fused 2x2 conversion:
four source samples produce both Y and averaged UV. A cold constructor guard
checks alignment; the sampler has debug assertions; black prefill derives from
the color functions. No new unsafe or full-coverage prefill branch was added.

Red letterbox/pillarbox chroma and mixed-block tests are committed. A width-limited
odd-height tuple now guards the previously untested height mask. Mutation checks
confirm the tests catch shifted chroma rows and removed height alignment, while
the constructor rejects misalignment. The committed benchmark runner verifies
50,000 cases (41,749 equal outputs, 8,251 equal rejections) before alternating
timings across five shapes, including bars. Fusion beat the row-slice-only variant;
current local timings are roughly 45-63% below 1.0.5 conversion time. Timing is
hardware/compiler/harness-sensitive, not a game FPS measurement.

The user plays League on Win11/RX 6700 XT; quitting/reopening restores FPS and they
do not think it falls again. Actual encoder/resumed recording remain unverified;
paired support reports were requested. The CPU fix is not a confirmed explanation.
The earlier GPU comparison on Win10/Radeon 780M found no consistent slowdown
(ratios 0.973-1.008), which does not clear the different user hardware/workload.

Work is on separate `fix/cpu-conversion-overhead`, based on develop, in sibling
worktree `clipline-cpu-perf-audit`. PR #201 and its canvas changes remain on
`fix/hybrid-window-canvas`; this branch does not include that unmerged fix.
See [the audit](docs/research/2026-09-11-nonexperimental-performance-audit.md) for
exact release SHAs, methods and limits. Raw evidence is under
`C:\Users\Dain\Desktop\CliplineNonexperimentalAudit-20260911`; revision evidence
is under `C:\Users\Dain\Desktop\CliplineCpuReview-20260911`.

Local gates pass: 1,548 workspace tests, fresh capture-cache warning-denied
workspace/all-targets Clippy, scoped formatting and diff checks. Independent
implementation review/byte comparison found no correctness issue. The eight
CPU tests and three layout tests pass; the reported PowerShell-path failure is
not reproduced here (`powershell.exe` resolves normally). No path workaround was
added to the unrelated worker test.
The revised debug app is open and responsive (PID 14088 at validation), with
frontend readiness confirmed. It uses this CPU-fix branch and the original shared
target directory; PR #201 remains separate. Existing local capture settings were
retained. Exact final-source comparisons also show 27-29% lower conversion time
than 1.0.4 for the three matching-aspect shapes on this host.

## Earlier checkpoint (2026-09-09): Nightly 1.0.5 published

PR #200 is merged into develop as `e6e0fca`, including Cursor's topology fix.
Nightly **1.0.5** ships its opt-in PrintWindow/fullscreen-display recorder from
release commit `a9a214eeb15f3597920fc4657d98e5cf62f56fd1`, with immutable tag
`nightly-v1.0.5`. The release commit was pushed to remote develop before tagging.
Release: https://github.com/Clipline-CC/clipline/releases/tag/nightly .
Successful workflow: https://github.com/Clipline-CC/clipline/actions/runs/34321165139 .

All seven public assets passed workflow staged/public byte comparison, plus an
independent public download/hash/size check. Both updater manifest signatures
verify the downloaded installers under the committed public key, using the same
minisign verification library and options as Tauri's updater. The rolling release
is a published prerelease targeting the exact release commit. Regular installer:
10,161,518 bytes; standalone: 336,294,951 bytes. GitHub release body now describes
the feature, activation path, limitations and release gates; workflow-produced
assets were not replaced.

The release-only diff contains version/runtime-review metadata and the release
plan. Local 1,546 workspace tests and fresh app-cache warning-denied Clippy pass;
tag-workflow tests and Clippy pass too. Feature-head Windows/Ubuntu CI, dependency
checks and Cursor review passed; the develop-only metadata push has no PR CI.
Microsoft Fixed Version 152.0.4191.62 remains current in the reviewed selector;
its CAB size/hash and Microsoft-signed executable verify, with review due October 9.
The full standalone configuration was exercised in a debug playback harness:
H.264/Opus reached ended with decoded audio, AV1 played, and unsupported HEVC was
correctly disabled. No local installers were built. See the 1.0.5 release plan.

Evidence: `C:\Users\Dain\Desktop\CliplineNightly-1.0.5-20260909`, including public
downloads, verification logs, workflow log and standalone playback events. The
normal local 1.0.5 debug app is open (PID 8684 at handoff), responsive, with the
experimental backend and automatic game detection still enabled. Broader game,
HDR/multi-monitor and A/V-offset investigations remain as documented below.

## Earlier checkpoint (2026-09-09): hybrid display topology recovery

Addressed Cursor's PR #200 review: ongoing hybrid capture no longer terminates
when monitor enumeration fails or the target monitor disappears. One complete
handle/info enumeration replaces the per-display re-lookups. Failed or partial
topology produces waiting/black and rejects in-flight pixels; subsequent valid
observations use the existing debounce to resume. Identity/protection failures
remain fatal. Existing display callers retain their best-effort enumeration.

Five added regressions cover unavailable/missing/partial topology, before/after
frame rejection, recovery and the existing multiple-monitor restriction. All
1,546 workspace tests pass on this machine; fresh capture-cache warning-denied
workspace Clippy passes. Independent review found no additional defects. This is
injected topology coverage, not physical hotplug validation. See the hybrid report.

Pushed fix: `a031ccd`; Windows/Ubuntu CI and security checks pass. A five-minute
borderless flip-fixture session fully decodes: 17,860 readable counters, one repeat,
zero backward jumps, plus black startup/exit frames. A second game recorded in
the same app instance. Parent+worker private memory was 108.2–115.5 MiB after warmup.
Pulse analysis shows a stable 71–72 ms video lead over audio (prior replay: 66–67 ms),
without accumulating drift; localize fixture/device vs recording timing before
changing timestamps. Native computer-use pipe was unavailable, so no new live
border screenshot or replay/fullscreen UI matrix is claimed. Clipline is open.
Evidence: `C:\Users\Dain\Desktop\CliplineTopologyTest-20260909`.

## Earlier checkpoint (2026-09-09): opt-in hybrid game capture

The user approved isolated experimental window capture plus whole-display capture
for fullscreen. Settings now offers **Experimental game capture (no border)**:
PrintWindow for windowed/borderless, guarded Desktop Duplication for shell-reported
fullscreen. Direct DWM remains a separate, unsuccessful flip-game experiment.
Existing Auto/WGC and explicit display modes retain their behavior.

The selector is a global Windows heuristic restricted to one monitor, exact
foreground HWND and full-monitor bounds, with identity/protection and postcapture
checks. Unknown states/transitions emit black while audio continues. Display mode
can include overlays; this is not guaranteed desktop isolation. Worker requests
are bounded, late pixels rejected, and eager-source pacing cannot spin indefinitely.
A reproduced mock focus-loss failure now rebuilds flip buffers on state changes.

Two complete Win10/Radeon 780M mock matrices passed with FSO disabled/enabled:
automatic sessions, stereo audio, 30-second replays, fullscreen motion, overlap
exclusion, resize and minimize/restore. Both ran in the same app instance.
See [the report](docs/research/2026-09-09-experimental-hybrid-game-capture.md) for
frame-repeat counts, evidence hashes, short resource samples and limitations.
Actual games, multimonitor/DPI/HDR and long-duration stability remain unvalidated.
Local gates pass: 1,541 workspace tests, fresh app-cache Clippy with no warnings,
and MSVC /W4 /WX for the mock. Implementation commits: `0912544`, `3db7910`.

## Earlier checkpoint (2026-09-08): web and local surface-access research

Expanded Microsoft/AMD API review found no new game-only native-exclusive source.
Local ordinal 100 DwmpDxGetWindowSharedSurface exists; one inspected branch calls
the same user32 export already tested, and its documented producer-update contract
is not a read-only application capture interface. Presentation-history logical
IDs do not have a documented conversion to openable game buffers. DirectComposition
HWND wrapping requires layered windows; newer presentation APIs require Win11.

See `docs/research/2026-09-08-fullscreen-surface-api-research.md`. Private capture
exports are recorded as unresolved leads, without guessing their ABI or invoking
them. No further capture, elevation, global setting or backend change occurred.
A local technical-inquiry evidence package is prepared but has not been sent.
The next useful evidence is a concrete fresh-surface acquisition contract, not
another variation of the stale reader. The original requirements remain in force.

## Earlier checkpoint (2026-09-08): D3D9 producer also freezes under traced exclusive

The independent hardware D3D9Ex rendering mock passes before/after borderless
through PrintWindow and both DWM readers, but all retain counter 1311 during
native exclusive. Concurrent Legacy Flip events cover every exclusive stage
(267/184/189/190); all 448 telemetry rows retain foreground and 1280x720 geometry.
Actual swap-chain state is verified and no non-presenting status overlaps capture.
This extends the reproduced failure beyond the previous D3D11 producer.

See `docs/research/2026-09-08-d3d9-producer-control.md`. Local setup fixes allow
the new mock name in the PrintWindow worker copy and recover its D3D9 mode-change
notification after UAC. Setup failures are excluded. The copied compatibility
setting is restored; helpers exited; no production backend changed. Experimental
game-only exclusive capture remains unresolved, with no new passing mechanism.

## Earlier checkpoint (2026-09-08): alternate reader and preservation controls

An original local D3D9Ex reader passes the blt positive (46 reads/45 changes),
but reads the same static non-game DWM pixels as D3D11 on the flip fixture.
Retaining the returned LUID works on the positive; retaining returned flags
causes surface-unavailable errors. Local signed-user32 inspection shows these
arguments are read as well as written; the probe's zero initialization remains
supported by the positive control. No production code changed.

An otherwise identical FLIP_SEQUENTIAL mock does not recover fresh fullscreen
pixels either. Both original and sequential matrices pass borderless PrintWindow
before/after and freeze during reported exclusive. These new matrices are
explicitly **untraced** after Windows canceled the PresentMon UAC launch; earlier
Legacy Flip traces do not classify them. See
`docs/research/2026-09-08-dwm-reader-controls.md` for counts, hashes and limits.
Copied-fixture settings are restored and helpers exited. The user's objective
remains making experimental window capture work in fullscreen; no passing route
has been found and no source tradeoff is awaiting approval.

## Earlier checkpoint (2026-09-08): unchanged-resolution fullscreen control

The subsequent elevation comparison also fails: actual administrator-token
PrintWindow/DWM probes read the same stale content as ordinary probes against
the same normal-integrity mock. All 1,792 presentation events are Legacy Flip.
PrintWindow remains at counter 457 at both privilege levels; elevated DWM has
88 unchanged reads. Previous prompts elevated only PresentMon; this comparison
explicitly elevated capture workers after explaining that scope to the user.
Clipline and the fixture remain unelevated. Evidence is appended to the same
surface-continuity report below. The copied fixture setting was restored.

User clarified the objective remains fixing experimental window capture for
fullscreen. Tested the unchanged flip fixture borderless -> native exclusive ->
borderless at constant 1280x720, with concurrent PresentMon and 300 geometry rows.
PrintWindow passes both borderless phases (51 valid reads / 50 advances each)
but freezes in exclusive (51 valid reads, all counter 5552). Direct DWM reads 88
unchanged frames in exclusive. Both exclusive stages are entirely Legacy Flip.
This rules out display resolution changes as the sole explanation, without
identifying a capture code defect or proving every possible route impossible.
See `docs/research/2026-09-08-fullscreen-surface-continuity.md`. The copied fixture
setting was restored, helpers exited, and production recording is unchanged.

## Earlier checkpoint (2026-09-08): local API audit confirms remaining source limitation

Read-only WinRT metadata checks on build 19045 confirm that `IsBorderRequired`
and `GraphicsCaptureAccess` are absent. AppRecordingManager is present, but its
public contract records the calling UWP app; neither that manager nor the reviewed
Game Bar widget API exposes another game's isolated frames. No WGC session or
system setting change was made. See `docs/research/2026-09-08-capture-api-audit.md`.

No passing native-exclusive, game-only, non-injected mechanism has been found.
Continuing the borderless PrintWindow path or explicitly allowing full-display
recording changes a requirement; neither is silently selected or called a strict
exclusive fix. The user has been asked which direction is acceptable. Production
capture remains unchanged and Clipline is open with capture paused.

## Earlier checkpoint (2026-09-08): direct DWM and thumbnail route fail under Legacy Flip

Completed both controls with concurrent PresentMon: all 1,202 source events were
Hardware: Legacy Flip, including 306 during direct DWM sampling and 388 during
thumbnail-host PrintWindow. Direct DWM read 148 unchanged white/black frames.
Thumbnail PrintWindow returned game pixels, but all three saved snapshots are
identical at counter 304 while the live source advances 900 to 2310. Correcting
the thumbnail's changed scale did not recover fresh content. Both probes failed.

The windowed thumbnail-host PrintWindow control did show correct colors and
advancing saved counters (214/453/688); that positive does not extend to native
exclusive. The copied fixture setting was restored and verified, all helpers
exited, and no production backend changed. Evidence and limits are in
`docs/research/2026-09-08-dwm-native-exclusive-followup.md`.

## Earlier checkpoint (2026-09-08): FSO comparison does not repair window capture

The user-approved elevated PresentMon control completed: all 1,201 frames of the
original flip mock used Hardware Composed: Independent Flip (a hardware overlay
plane), despite the application reporting exclusive. This is not measured native
exclusive ownership, and prior untraced runs must retain that qualification.
No production code changed. See
`docs/research/2026-09-08-fullscreen-presentation-trace.md`.

The copied-fixture A/B is now complete. With FSO enabled, all 1,201 frames used
hardware-composed independent flip; with FSO disabled, all 1,201 used Hardware:
Legacy Flip. Both fresh flags=2 PrintWindow probes immediately failed mock counter
validation. The latter trace establishes native-exclusive presentation during the
failure, using direct QPC alignment. The enabled CSV required correction for a
double timezone conversion in PresentMon 2.5.1. This ends the tested FSO/PrintWindow
branch, not all possible API research. No new classified DWM/display test occurred.

The copied executable's compatibility value was restored to absent and verified.
No account/group/global settings changed. UAC setup failures are excluded from
capture evidence. Local helpers now wait for consent, retain the process handle,
record explicit status, use QPC timestamps and restore the test setting on failure.

During reopening, a valid saved display showed an unavailable rail tooltip until
Settings loaded the UI display list. The fallback label now uses the saved display
identity when no friendly name is cached. Backend capture had succeeded; this was
a startup label defect, not display loss after the fullscreen experiment.
Verified the raw saved ID before opening Settings and friendly name afterward.
All 1,531 workspace tests (CI=1) and warning-denied Clippy passed after cleaning
the app crate; rebuilt and reopened Clipline with capture paused. Screenshots and
gate logs are in `C:\Users\Dain\Desktop\CliplineAspectTest-20260908-141713`.

## Earlier checkpoint (2026-09-08): fullscreen recordings preserve aspect

GPU and CPU conversion now fit source/crop aspect into fixed output dimensions
with defined black padding. A 720x480 fullscreen source becomes 1080x720 content
inside 1280x720 output, with 100-pixel side bars. Neutral CPU/layout tests and real
Radeon pixel readback pass. A 75-second flip-mock transition run saved a decodable
session and F6 replay with correct geometry and stereo audio; the steady replay
tail has 1,686 frames, 1,685 counter advances and zero repeats. See
`docs/research/2026-09-08-fullscreen-aspect.md` for evidence and limits.

Strict game-only exclusive capture remains unresolved. Signed standalone
PresentMon's PID-scoped non-elevated trace failed with access denied. A bounded
UAC trace helper is prepared locally, but has not been run elevated; no FSO or
account-group settings changed. Classify actual presentation before interpreting
future FSO A/B window-capture controls. DWM/PrintWindow remain experimental.

## Earlier checkpoint (2026-09-08): full-display intent is selectable and persistent

Capture target now offers named full displays and a separate primary-full-display
choice. Named selection persists `capture_mode=display_monitor` and
`capture_display_id`, routes to full-monitor capture without a crop, and fails for
a missing display identity instead of choosing primary. Legacy region/primary
modes retain their identity; matching a display rectangle no longer implies a
full-display selection. Legacy region clamping/recovery itself is unchanged.

Saved the new option through the UI on this Windows 10 AMD machine, then recorded
75 seconds with two windowed/exclusive cycles and an F6 replay. Decoding succeeded;
the steady replay tail has 1,685 frames / 1,684 counter advances / zero repeats,
stereo audio and no yellow border in sampled live views. A simulated missing ID
survives restart and Save as unavailable. Workspace tests (CI=1, 1,525) and fresh
app-cache warning-denied Clippy pass. Evidence and media hashes:
`docs/research/2026-09-08-full-display-selection.md` and
`C:\Users\Dain\Desktop\CliplineFullDisplayTest-20260908-134725`.

Strict game-only exclusive capture is still unresolved. Reviewed documented AMD
and kernel alternatives select displays; the similarly named documented DWM API
is a Windows 7 driver/runtime presentation interface. No new source-isolated
capture contract was found, and no monitor path is labeled game-only. DWM and
PrintWindow remain experimental, with exclusive negatives preserved. Actual games
remain unavailable, and mode-change aspect-ratio scaling remains a separate issue.

## Earlier checkpoint (2026-09-08): exclusive display capture recovers across mode changes

Fixed DXGI access-loss ownership/reseeding and invalid-region error handling.
Reopening drops the invalid interface first, retries the same output with bounded
waits and rate-limited diagnostics, and seeds fresh pixels without resetting PTS.
A fixed region that no longer fits returns a non-timeout error rather than
recording frozen video. Neutral ownership/geometry tests and a seeded cadence
regression test cover these paths; live fullscreen transitions cover reseeding.

On this Windows 10 / Radeon 780M machine, explicit `primary_monitor` controls now
record exclusive blt/flip mocks with H.264, stereo Opus and F6 replays. A 65-second
blt run remained foreground/exclusive; its 1,800-frame replay had three repeated
counters, no invalid pixels, and ~95..104 MiB main-process private memory after
warm-up. A 75-second flip run recovered through two windowed/exclusive cycles.
Live screenshots show no yellow border. A fixed 1280x720 region correctly stops
with a visible error when the display changes to 720x480.

This is display capture, not automatic game-only capture. The display dropdown
still serializes a fixed region; following monitor mode changes requires explicit
persisted full-display intent. Original settings are restored after controls.
DWM and all PrintWindow flag variants still fail exclusive window capture; their
experiments remain outside production. Full-monitor resize currently stretches
to the fixed encoder aspect ratio. Real games and long-session behavior remain
unverified. See `docs/research/2026-09-08-exclusive-fullscreen.md` and local evidence
`C:\Users\Dain\Desktop\CliplineExclusiveTest-20260908-125432`.

## Earlier checkpoint (2026-09-08): native PrintWindow records 720p60 with audio and replay

`cargo run -p clipline-capture --example print_window_record -- --help` exposes a
standalone experiment, never a production backend. It isolates synchronous capture
in a supervised child, checks target/protection/geometry, crops client BGRA, uploads
on the shared D3D device and uses existing AMD H.264 MFT/WASAPI/Recorder code. A
two-second deadline kills/reaps the worker immediately; a kill-on-close job protects
abrupt parent exits. The replay ring has byte/time limits. Failures preserve valid
partial sessions and diagnostics; fixed-resolution resize/minimize currently stop.

Windowed and borderless blt/flip mocks produced decodable video, stereo Opus and
trailing replays with overlap excluded and no yellow border observed. Strongest
run: 60 seconds, 1280x720, 60 FPS, 3,600 frames / 3,599 counter advances, no repeats;
mean PrintWindow 11.36 ms, recorder private memory ~96 MB after warm-up. This does
not establish tear-free capture, real-game support or long-session performance.

Outstanding: exclusive fails (flip invalid pixels, blt frozen); visual pulse leads
audio by ~78..85 ms versus ~34 ms in an earlier explicit DXGI control. No timing
offset was applied. Separate FFmpeg/AMF encoding ignores the requested GOP interval
in a direct control and trips the ten-second pipeline guard; native MFT succeeds.
No production capture/encoder changes were made for this prototype. Automatic
game-only app capture remains blocked. See
`docs/research/2026-09-08-print-window-recording.md` for commands, exact measurements,
negative controls and media hashes. Evidence is under
`C:\Users\Dain\Desktop\CliplineNativePrintTest-20260908-111424`.

## Earlier checkpoint (2026-09-08): PrintWindow captures flip windowed/borderless in isolation

The DWM failure matches redirection-surface limitations, not a reproduced stale
texture cache. A live DWM thumbnail still reads as only its helper's background
through the shared-surface export. `PrintWindow(PW_RENDERFULLCONTENT)` does return
fresh flip windowed/borderless content, including when Clipline covers the source.
Exclusive fullscreen remains frozen/blank for both mock presentation types. A
one-minute overlapped run had 1,292 reads / 1,291 changing native mock counters,
no errors, ~11 ms average API latency, and similar initial/final private bytes.
The PowerShell harness achieved ~21.5 samples/s; this is not native recorder
throughput or a synchronization guarantee.

`scripts/test-print-window.ps1` provides a separate process with an external timeout,
identity/affinity checks, evidence, and optional mock color/counter validation.
Worker exit-code preservation, invalid/blank pixels and >2s progress gaps were
reviewed and fixed. The DWM probe/controlled runner now support `--require-motion`
to reject all-identical animated-target runs after preserving evidence. Production
capture remains unchanged. Native bounded frame delivery/timestamps, sustained
border observation, recovery, real games and end-to-end PrintWindow recording
remain required before integration. See
`docs/research/2026-09-08-window-capture-blockers.md` for exact scope and commands.

## Earlier checkpoint (2026-09-08): native mock games isolate DWM presentation failures

`scripts/build-mock-games.ps1` builds hardware D3D11 blt/flip executable fixtures
with generated stereo audio; see `docs/mock-games.md`. Both register and are
detected in Clipline. Explicit DXGI rejects their automatically selected window
sources, so automatic game-only capture/replay remains blocked. The native DWM
matrix captures blt windowed/borderless content but freezes in DXGI exclusive;
flip windowed/borderless/exclusive all return stale white/black surfaces. This is
a reproducible native case for the earlier browser failure, not evidence that all
GPU windows fail. See `docs/research/2026-09-08-mock-game-validation.md` for exact
counts, hashes, fixture limits and local evidence. Keep production DWM disabled.
A separate 30-second display-control replay of the flip mock decodes all 1,800
frames with correct stereo tones and silent intervals. Fixed the mock's short
waveOut buffers after they reproduced underruns; no recorder audio code changed.
The app remains open, paused, with both mock paths registered and automatic game
switching off. Both the Save button and global F6 with the native mock foreground
save valid 30-second display replays. Automatic full-session acceptance remains
blocked by the window-source restriction.

## Earlier checkpoint (2026-09-08): AMD display recording works; DWM WebGL fails

Official AMD driver `32.0.31041.1004` and Microsoft C++ Build Tools are installed on
the Windows 10 Home 19045 / Radeon 780M machine. Clipline builds and launches.
Desktop Duplication + AMD AMF H.264 saved and played a 30-second replay and decoded
a 126.5-second session without errors; live sampled views have no yellow border.
Runtime diagnostics confirm the actual DXGI backend. The initial output-audio
failure (`0x80070490`) is resolved for this PiKVM host by a user-installed VB-CABLE
virtual device. Clipline captures `CABLE Input`; a saved H.264+stereo Opus session
decodes correctly with the expected 440/880 Hz tones and one-second silent gaps.
Microphone and game-process audio remain unvalidated. Two extra VB-Audio entries
report code 10, while the selected virtual endpoint works. A settings-triggered
DXGI restart failed once with `0x80070057`; manual start succeeded, with no WGC
fallback. Preserve this separate transition failure for follow-up.

The DWM GDI fixture works on AMD, including overlap exclusion/resize/restore and a
five-minute run without sustained memory growth. **AMD-accelerated WebGL fails:**
white windowed / gray browser-fullscreen surfaces with zero pixel changes while
the actual AMD scene animates. Do not integrate the probe into production. Games
and exclusive fullscreen remain untested; game installation/login prerequisites
are still missing. Display recording is not isolated game recording.

Explicit Desktop Duplication now stops on initialization/first-frame failure and
rejects window sources instead of silently using WGC. Auto/WGC defaults and settings
serialization are unchanged. Four neutral regression tests, workspace tests and
fresh-app-cache warning-denied workspace Clippy pass locally; independent review
found no remaining WGC route for explicit DXGI. Clipline is open for testing.
The no-fallback fix was pushed to PR #200 (`c5960c3`) and both Windows/Ubuntu CI
passed (run `34200829938`); the publication/linker/driver blockers below are historical.

Evidence and exact limits: `docs/research/2026-09-08-win10-amd-recording.md`.
Local artifacts: `C:\Users\Dain\Desktop\CliplineWin10E2E-20260908-031609`.
Private desktop captures/support ZIPs remain local. Verified LGPL FFmpeg is staged;
the debug launch uses its verified local path through `CLIPLINE_FFMPEG`.

## Earlier checkpoint (2026-09-08): DWM runtime repair and software baseline

Continued PR #200 from `e6dd13a2` on physical Windows 10 Home 19045 / Ryzen 9 7940HS.
The original probe's `--help` and `--list` both failed before capture with `0xC0000135`.
Official Microsoft x64 `vcruntime140.dll` 14.51.36247.0 deployed app-locally fixes both
commands without rebuilding the executable or installing a global runtime. The Desktop
copy now includes that DLL and a corrected launcher; the original launcher is backed up.
New package/runner scripts check native exits before starting the fixture, preserve timeout
logs, validate runtime identity, and keep desktop-title logs outside the distributable.
PowerShell 5.1 regression tests pass and are configured for Windows CI.

The installed GPU driver is still **Microsoft Basic Display Adapter 10.0.19041.3636**.
DWM and WebGL both use **Microsoft Basic Render Driver**. A 22-second controlled run
returned 1,110 reads, excluded the overlapping magenta window, and recovered after resize
and minimize/restore; all 176 errors were while minimized. Sampled desktop views showed no
yellow border. A five-minute run returned 17,400 reads; steady working set was 10.95–14.03 MiB,
private memory 5.09–6.69 MiB, handles 157–160, with no sustained upward trend observed.
These software-fixture results do not establish AMD acceleration, game compatibility,
exclusive fullscreen, or synchronized/tear-free frames. No production capture changes.

AMD-signed Adrenalin 26.8.1 was downloaded, but Windows administrator approval was canceled;
no driver installation or reboot occurred. No League/Valorant/Riot installation was found
in uninstall records or standard directories. Local workspace tests and Clippy cannot
compile because MSVC `link.exe` is absent. Full results, hashes, evidence paths, and next
steps: `docs/research/2026-09-08-dwm-probe-win10-validation.md`. Next establish the AMD driver,
verify the actual renderer, then test installed/logged-in games in separate rendering modes.
Publication is also blocked: Git lacks credentials and the GitHub app rejects both commits
and PR comments with HTTP 403. Changes remain on local `dwm-win10-validation`; PR #200 still
has head `e6dd13a2`. Patches, a Git bundle, and the repaired ZIP are saved with the evidence.

## Checkpoint (2026-09-06): Nightly 1.0.4 published

Published [Nightly 1.0.4](https://github.com/Clipline-CC/clipline/releases/tag/nightly) from
`c455423898fc227f0a2dba8fae41b199827d871c`, with immutable tag `nightly-v1.0.4`.
Includes PRs #191, #193, and #194: integrated Library groups and compilation lifecycle fixes,
module decomposition, and distinct/contrasting favorites in Pink and Light.

The [Nightly Release action](https://github.com/Clipline-CC/clipline/actions/runs/34014275405)
passed tests, warning-denied Clippy, pinned runtime verification, both installer builds, and all
seven public-download hash comparisons. Independent direct public downloads also matched every
asset's SHA-256; both signatures embedded in the updater manifests verified against the committed
public key. Regular installer: 10,118,799 bytes; standalone: 336,243,271 bytes. Rolling release
target/state and the exact seven-asset set were confirmed. Release-body notes document the changes
and release-only diff; workflow-generated asset files were left unchanged.

Standalone now pins WebView2 Fixed Runtime 152.0.4191.62, reviewed through 2026-10-06. Local playback
and metadata-only release preparation evidence is in
`docs/superpowers/plans/2026-09-06-nightly-1.0.4.md`.

## Checkpoint (2026-09-07): isolated DWM capture feasibility probe

Branch `improve-windows-10-support` was fast-forwarded to Nightly 1.0.4 (`c4554238`) before
building this experiment. `cargo run -p clipline-capture --example dwm_probe -- --help` exposes
a standalone, explicit-window probe, not a selectable Clipline capture backend. See
`docs/dwm-probe.md` for Windows 10 tester instructions and
`docs/research/2026-09-07-windows-10-support.md` for the API/support investigation.

The probe dynamically resolves `user32!DwmGetDxSharedSurface`, selects the returned adapter,
reads a supported SDR texture into owned staging, and writes local BMP samples/CSV statistics.
It never starts WGC or injects into a game, never closes the borrowed graphics handle, rejects
capture affinity/unknown synchronization, and does not promise producer frame synchronization.
All new unsafe code is confined to `examples/windows/dwm_probe.rs`; app behavior is unchanged.

Initial live checks on **Windows 11 26200 / RX 6700 XT** captured an animated controlled window,
handled resize and minimize/restore, and returned target content while a magenta test window
covered it. 22-second development build run: 973 readable samples, 859 changed sampled hashes,
176 minimized-window errors. An 8-second overlap run had 368 reads, 266 changed samples, and
zero errors. These are sampling observations, not game FPS benchmarks; a compiler was running
during the overlap check. The first fixture used unbuffered GDI paint and one snapshot showed
partial repaint content; the fixture now double-buffers. Tearing/production suitability remains
unproven. Windows 10, League, Valorant, HDR, hybrid GPU, and sustained-memory validation remain.

Plan-first failing checks for arguments and BMP row pitch were followed by passing tests;
workspace tests and fresh-capture-cache warning-denied workspace Clippy pass. Independent
unsafe/lifetime review found no blocker to an experimental
probe. Repository-wide formatting check exposes pre-existing formatting differences in the
1.0.4 baseline; the new Rust example files pass rustfmt without touching unrelated files.

Packaged release executable also passed an 8-second controlled overlap run: 467 reads, 305
changed samples, zero errors, 58.36 reads/s, mean probe read cost 1.77 ms. Working set was about
36 MB after startup over this short sample. Draft PR: https://github.com/Clipline-CC/clipline/pull/200.
The optimized executable and instructions are packaged locally in
`target/dwm-probe-windows-x64.zip`; this is an experimental tester build, not a Clipline release.

## Checkpoint (2026-09-06): PR 193 integration with develop

Resolved the PR 191 overlap without restoring the monolithic files. Group-aware deletion lives in
`library/delete.rs`, its unlocked file helper in `library/metadata.rs`, and guarded compilation
publication in `library/compilation.rs`. Group mutations remain in `library/groups.rs`. The frontend
retains current-artifact visibility/cache fixes in `library.js`, integrated rendering in
`library-gallery.js`, and deletion eviction in `review-clips.js`.

The Boa group regressions now load the split Library scripts together and exercise combined
group/clip sorting and pagination. All affected production files remain under 1,000 lines.
Workspace tests and warning-denied workspace Clippy (fresh app cache) passed. An independent review
confirmed the relocated native lifecycle functions/tests match develop, with locked callers still
using the unlocked helpers.

## Checkpoint (2026-09-04): 1k-decomposition landed (PR #193, CI green both OSes)

Plan: `docs/superpowers/plans/2026-09-03-1k-decomposition.md`. Branch
`cleanup/1k-decomposition`, 6 conventional commits: plan, mp4 (trim/writer/box-header),
capture (pipeline/encoders/devices), storage (inventory/quota/recovery), app
(service/support/cloud/library splits, 361 dead imports removed), ui+tests (JS splits,
guardrail updates).

Review fixes folded in: P1 dead-prelude cleanup (file-level allows stripped, `--fix`
over-prunes repaired with test-scoped imports); P3 `support.rs` split part 2
(`app/support/bundle.rs` 501 lines owns report prep/upload/staging/bundle-build,
`support.rs` keeps state/redaction/snapshots at 708); walker/trim `decode_box_header`
guardrails restored against new `trim/` paths (production-code only, `mod tests`
stripped like the writer asserts).

Deferred as follow-ups, not rebuttals: P2 `service.rs` (857 lines, under 1k as-is), P4
facade preludes, P5 `test_support` dedup, P6 JS rail/group motion, P7 fragments. Bug-review
low adjudicated as non-finding: the dropped settings re-exports (`MatchEventSettings`,
`TimelineMarkerSettings`, `ReplayStorageMode` facade paths) have zero users tree-wide —
HEAD kept them alive with its own `#[allow(unused_imports)]`, so restoring would
reintroduce the P1 debt just removed.

Sharp edge learned: re-exporting `#[tauri::command]` fns via `pub use` does not carry the
generated `__cmd__` items — `setup.rs` addresses `support::bundle::prepare_bug_report`
directly.

Verification: `cargo test --workspace` 1491 passed / 0 failed, warning-denied workspace
Clippy clean after fresh `cargo clean -p` of the four touched crates. Awaiting user
in-app smoke test (record, trim, settings save, bug-report submit/cancel, library views)
on the running `cargo run -p clipline-app` build before merge to develop.

## Checkpoint (2026-09-05): PR 191 compilation lifecycle review fixes

Plan: `docs/superpowers/plans/2026-09-05-pr191-compilation-lifecycle.md`.

Supersedes the unconditional hiding policy below: only a live group's selected current compilation
is hidden. Stale, duplicate, legacy, and orphaned outputs remain visible for recovery/deletion,
including outputs made obsolete by adding a member. Reorder, ungroup, and member deletion evict
their deleted compilation entries from the frontend cache, so restoring an old member order cannot
reuse a missing file. Compilation publication validates its captured fingerprint under the existing
mutation lock and removes the temporary output if membership changed during encoding.

Behavioral regressions cover visibility and reorder-back reuse in Boa, and staged native publication
after member removal/addition. Workspace tests passed, including local device tests; JavaScript
syntax checks and warning-denied workspace Clippy (with a fresh app cache) passed.

## Checkpoint (2026-08-30): Groups integrated into the Library

Plan: `docs/superpowers/plans/2026-08-30-integrated-groups-library.md`.

The Groups filter now sits beside Has markers. Group cards no longer render under a dedicated
Groups divider; they use the same sort, date/game/session grouping, pagination, and heading flow as
ordinary Library cards. A generated `source_group` compilation remains cached for group Copy and
Upload, but no longer appears as a second top-level Compilation card.

Verification: Node syntax checks, focused Groups UI contract, `cargo test --workspace`, and
warning-denied workspace Clippy all green. One unrelated capture cadence test failed its first
timing-sensitive workspace run, passed alone, then passed in the full rerun.

Greptile follow-up found that hiding every `source_group` output could strand stale compilations
after a reorder or last-member removal, and that synthetic group cards lacked fields consumed by
game, session, and Most markers controls. Exposing stale outputs as ordinary Compilation cards fixed
recoverability but violated the product's single Group concept. The final ownership model keeps all
generated compilations inside their group and invalidates them before reorder, ungroup, or ordinary
single/bulk member deletion; active uploads and filesystem failures block the mutation. Homogeneous
groups use their shared game/session bucket, mixed groups use explicit Multiple games/sessions
buckets, and marker sorting sums member markers.

Follow-up verification: Node syntax checks, focused Groups UI contract, `cargo test --workspace`,
and warning-denied workspace Clippy all green; independent adversarial traces confirmed the
compilation ownership and grouping edge cases.

## Checkpoint (2026-08-30): Durable group reorder recovery

Plan: `docs/superpowers/plans/2026-08-30-group-order-journal.md`.

Best-effort reverse writes could still leave mixed order if the initial write and rollback both
failed. Reorder now atomically publishes `.clipline-group-order.json` with every prior sidecar value
before changing any member. Immediate rollback and every production Library scan replay that journal
idempotently; a blocked recovery keeps the journal and fails the scan, so playback/export never
consume partial order. The app-wide clip-mutation lock prevents scans, reorder commits, rename,
ungroup, deletion, upload cleanup, favorites, and GC racing the journal.
Journal publication and every replaced sidecar are flushed before journal deletion, so power loss
cannot persist deletion ahead of the order writes. Successful commit atomically renames the journal
to a write-through `.committed` marker before best-effort cleanup; restart treats that marker as
committed order, while an unrenamed journal always means rollback.

The regression test creates a partial order plus a deliberately blocked sidecar restore, proves the
Library scan fails without deleting the journal, removes the obstruction, then verifies the next
recovery restores order and removes the journal.

Verification: 11 focused Groups tests green, all 125 UI contracts and 639 app tests green,
`cargo test --workspace` green, and warning-denied workspace Clippy clean.

## Checkpoint (2026-08-30): Unicode compilation fingerprint parity

Plan: `docs/superpowers/plans/2026-08-30-group-fingerprint-unicode.md`.

The frontend Windows path key uses Unicode `toLowerCase`, but Rust used `to_ascii_lowercase`, so an
uppercase accented character in any member path made every compilation cache lookup miss. Rust now
uses `to_lowercase`; the fingerprint contract includes `D:\Clips\ÉCLAIR.mp4` versus verbatim
`\\?\d:\clips\éclair.mp4` and pins the shared `windows:d:\clips\éclair.mp4` bytes.

Verification: focused regression green, `cargo test --workspace` green, and warning-denied workspace
Clippy clean.

## Checkpoint (2026-08-30): Groups second review follow-up

Plan: `docs/superpowers/plans/2026-08-30-groups-second-review.md`.

The second report was pinned to pre-follow-up commit `21b0966b`; its fresh-member reorder and stale
compilation P2s, atomicity/timeout/command-length clusters, and endpoint concern were already fixed
at `6341ac8c`. The remaining external-drop finding was valid: with native drop interception disabled,
the app now cancels document-level `dragover` and `drop` defaults so Explorer files cannot navigate
the WebView away from Clipline while group row handlers still receive internal drags.

Rust and JavaScript now share Unicode lowercase group-name keys, so names such as `Éclair`/`éclair`
cannot split native membership behind one UI card. Reorder refuses corrupt or unreadable member
sidecars instead of replacing them with defaults. A failed compilation duration probe falls back to
summed member duration, avoiding an orphan after publish. Non-group titled exports retain legacy
kind/sidecar behavior.

Group card visibility is derived from member predicates under kind, marked, game, and text filters.
Group picker submission and per-group compilation creation are single-flight, and the playback rail
policy now reads `activeGroupName` rather than rebuilding/sorting all groups on each sync tick.

Verification: Node syntax checks clean, all 125 UI contracts and 638 app tests green,
`cargo test --workspace` green, and warning-denied workspace Clippy clean.

## Checkpoint (2026-08-30): Groups PR review blockers

Plan: `docs/superpowers/plans/2026-08-30-groups-pr-review.md`.

Freshly exported members can reach the UI as `\\?\D:\...` while Library scans return `D:\...`.
The old exact backend comparison made first-use drag and Alt+Arrow reorders fail. Reordering is now
one `reorder_group(name, ordered_paths)` call: every path is validated once, Windows device prefixes
and case are normalized, the group is scanned once, and changed sidecars roll back if a later write
fails. This deletes the neighbor-move protocol and its N scans/N×member writes.

Compilation reuse no longer depends on process-local maps, invalidation sets, or a format-version
literal. Each compilation persists `source_group_fingerprint`, built from normalized ordered member
paths; the UI compares it directly with the current group. Reorder, membership changes, restart,
compilation deletion, and same-name group recreation therefore reject stale media without mutable
cache state. Deleting a group also deletes its generated compilations.

The member context menu now offers **Remove from group**, clearing only group metadata and keeping
review on a surviving neighbor. Group rail visibility runs through the existing event/play/metadata
policy functions, while the gallery renderer no longer reaches into review chrome.

Group compilation and normal share export now use one encoder fallback runner, one overall deadline,
bounded diagnostics, and the existing lifecycle cancellation generation. Every member video and
audio stream is padded/trimmed to the same endpoint before concat. The real five-member smoke
produced 96.533 s video and 96.530 s stereo Opus audio, a 3.3 ms endpoint delta. The group cap is
backed by an actual UTF-16 command-length check before `CreateProcessW`, so unusually long paths
fail clearly instead of overrunning Windows' command-line ceiling.

Verification: Node syntax checks clean, all 125 UI contracts and 636 app tests green,
`cargo test --workspace` green, and warning-denied workspace Clippy clean. The one unrelated memory
cache timing test failed once in an earlier run, then passed twice in isolation and in both complete
reruns.

## Checkpoint (2026-08-29): Group mixed-audio concat boundary

Plan: `docs/superpowers/plans/2026-08-29-group-compilation-amix-boundary.md`.

Real Output and Microphone tracks can end about 180 ms apart. At the shorter stream's EOF,
`amix=duration=longest` could emit a tail frame with `pts=NOPTS`; the existing
`asetpts=PTS-STARTPTS` preserved that invalid value and FFmpeg intermittently returned
`-1094995529` at the group concat boundary. Both source files decoded cleanly and the old
single-stream graph succeeded. The mixed branch now rebuilds monotonic timestamps directly from
audio sample count with `asetpts=N/SR/TB`, preserving the longer track without extra staging.

The original real graph reproduced the failure. `ashowinfo` pinned the first bad frame, while the
one-line timestamp fix passed the same unpadded graph 12/12 times. A separate corrected
96.5-second compilation produced one H.264 video plus one stereo Opus mix.

Verification: `cargo test --workspace` green and warning-denied workspace Clippy clean.

## Checkpoint (2026-08-29): Group upload audio and cloud state

Plan: `docs/superpowers/plans/2026-08-29-group-upload-audio-state.md`.

The missing microphone was upstream of Cloud. Real repro members each contain `0:output` and
`1:microphone`, but compilation discovery reduced `audio=2` to a boolean and FFmpeg hardcoded
`a:0`. `CompilationInput` now retains the audio count; every stream is normalized to 48 kHz stereo,
multi-stream members use `amix` with longest duration/zero dropout/normalization, and the resulting
single Opus stream feeds the existing cross-clip concat. Zero-audio members still receive silence.

The group upload icon also bypassed normal record state. Group mode now resolves the matching local
`source_group` compilation clip, looks up its ordinary persisted cloud record, and uses the same
queued/uploading/uploaded/shareable rendering and click behavior as normal clips. Public/unlisted
uploads become Copy group cloud link; private uploads open the cloud page. Existing compilations
are reused for Copy/Upload only when their persisted ordered-member fingerprint matches. Legacy
stream-0-only outputs lack that fingerprint and are deliberately not reused.

A real discrimination smoke used silent stream 0 plus an 880 Hz stream 1; the compilation measured
`max_volume: -21.2 dB` and contained one stereo Opus stream, proving the formerly omitted second
stream reaches output.

Verification: Node syntax checks clean, all 125 UI contracts green, `cargo test --workspace`
green, and warning-denied workspace Clippy clean.

## Checkpoint (2026-08-29): Library metadata order and group rail layout

Plan: `docs/superpowers/plans/2026-08-29-library-metadata-and-group-rail.md`.

Local clip and group cards now share one metadata formatter with duration first, size second, and
relative modified time third; optional queue/marker context follows those primary fields. Group
aggregation now sums member size as well as duration and latest modification, replacing the old
`2 clips · 0:33` line with the same `0:33 · 31.4 MB · just now` shape used by normal clips.

The group rail text overlap came from a generic event-button grid competing with the group-specific
grid, plus a stray unmatched closing brace at that CSS boundary. Group rows now use an explicit
flex layout: the poster owns a fixed 52px basis, the body owns the remaining width with
`min-width: 0` and `overflow: hidden`, and title/meta ellipsize only inside that body.

Verification: Node syntax check clean, all 125 UI contracts green, `cargo test --workspace`
green, and warning-denied workspace Clippy clean.

## Checkpoint (2026-08-29): Group context actions and header controls

Plan: `docs/superpowers/plans/2026-08-29-groups-context-actions.md`.

Group member rows now right-click into the existing app-owned context menu with only Delete shown.
The normal `clipContextTarget`/`clip-menu-delete`/`deleteClip` flow stays authoritative. Deleting
the active member selects the next surviving member (or the previous one at the end); the group
review closes only when no member survives.

The bottom Export compilation / Upload compilation row is deleted. Group mode keeps the standard
review-header Explorer, Copy, Upload, and Delete icons: Explorer reveals the current member, Copy
creates the authoritative compilation then uses `copyClipToClipboard`, Upload creates it then opens
the existing upload dialog, and Delete confirms once before bulk-deleting all group members.
Rename remains hidden because group rename is still out of scope.

Drag feedback now scales/fades the source, opens an animated eight-pixel insertion gap above or
below the hovered target, and draws a glowing accent insertion line. Persistence still uses the
same native HTML drag pipeline and path-validated backend order command.

Verification: Node syntax checks clean, all 125 UI contracts green, `cargo test --workspace`
green, and warning-denied workspace Clippy clean.

## Checkpoint (2026-08-29): Group drag interception and playback bridge

Plan: `docs/superpowers/plans/2026-08-29-groups-drag-and-playback.md`.

The non-working group drag was a Tauri/WebView ownership conflict, not the reorder command. Tauri's
native Windows file-drop handler defaults on and consumed the gesture before HTML `dragstart`, so
`groupDragSourcePath` remained empty and the backend was unreachable. The main-window config now
sets `dragDropEnabled: false`; Clipline has no native `DragDropEvent` consumer to lose. The entire
clip row remains the HTML drag target. Visible arrows and the drag glyph are removed; focused rows
retain Alt+Up/Down as the no-extra-chrome keyboard equivalent.

Group playback now primes the next member in one reusable muted video layered over the main stage.
At the boundary, that prepared video (or its poster while still buffering) covers the ordinary
main-player source replacement, then hides as soon as the main video emits `loadeddata`. This
removes the black/blank visual gap without introducing a second player state machine; audio and
selected sidecars remain authoritative on the existing main player, so this is visual gaplessness,
not sample-continuous audio mixing.

Verification: Node syntax checks clean, focused Groups contract green, `cargo test --workspace`
green, and warning-denied workspace Clippy clean. Live mouse drag/transition acceptance remains the
user handoff because Computer Use's native pipe is unavailable.

## Checkpoint (2026-08-29): Groups use the review player

Plan: `docs/superpowers/plans/2026-08-29-groups-player-view.md`.

The first Groups pass is refined around one top-level Library owner. Grouped trim files remain in
`clipsCache` and on disk but no longer render individual cards; search and group playback still see
them. The post-export deck action now says **Open group**. A group card combines up to four normal
lazy-loaded clip posters into a full-bleed/cutout mosaic with a fourth-photo polaroid treatment and
an overflow count instead of using a placeholder glyph.

The standalone group dialog is deleted. Opening a group puts its first member in the existing
review player, shows the group name and aggregate/member position in the header, and reuses the
Match events rail for ordered clip rows. Clicking a row loads that member, reaching `ended`
advances to the next member, and HTML drag/drop reorders through the existing path-validated move
command. Alt+Up/Down on the focused row is the keyboard-accessible equivalent. Per-member
rename/delete/share/trim chrome is hidden in group mode; compilation Export and Upload now live in
the review deck and still use the authoritative FFmpeg/cloud paths from the first pass.

Verification: Node syntax checks clean, all 125 UI contracts green, `cargo test --workspace`
green, and warning-denied workspace Clippy clean. The rebuilt app started against the real local
Library with one two-member group; startup/mosaic rendering produced no frontend warning or error
diagnostics. Computer Use's native pipe was unavailable, so click/drag visual acceptance remains
the user handoff.

## Checkpoint (2026-08-29): Ordered clip groups and compilation export

Plan: `docs/superpowers/plans/2026-08-29-groups.md` (plan commit `1f0ffe2`).

The review trim row now has a secondary **Add to group** action. It can create a named group or
append to an existing one while exporting the selected range. Membership is intentionally not a
new database: the existing per-clip `.clipline.json` document carries optional `{ name, order }`
group metadata. The first member creates the Library group card, normal clip rename/delete keeps
working through the existing sidecar ownership path, and the group disappears with its last clip.

Clicking a group card opens its ordered member view. Up/Down controls call one path-validated
backend command that rewrites authoritative order values. **Export compilation** runs a bounded
FFmpeg job over those authoritative members, letterboxes mixed dimensions to 1920×1080, converts
to 60 fps H.264/Opus, supplies silence for members without audio, and publishes an ordinary owned
`compilation` clip in the media root. **Upload compilation** creates the same local result and then
reuses the existing Cloud upload dialog and durable upload path. Cloud itself needs no group API.
V1 caps a compilation at 64 members to stay below the Windows process command-line ceiling; group
rename and moving old Library clips between groups remain deferred.

Verification: `cargo test --workspace` green; warning-denied workspace Clippy clean; all 125 UI
contracts green; Node syntax checks clean. A real managed-FFmpeg smoke joined landscape+audio and
portrait+silent inputs, encoded the exact 1080p60 H.264/Opus filter path, and decoded the output.
Rust 1.98's new `chunks_exact_to_as_chunks` warnings were cleared mechanically in commit `38f465b`
so the required warning-denied gate remains usable.

## Checkpoint (2026-08-30): PR #188 final-review fixes

Plan: `docs/superpowers/plans/2026-08-30-pr-188-final-review-fixes.md`.

The relocated upload payload writer and its 24-hour reaper now share the
`clipline-upload-` prefix, and the prune regression uses the actual `%TEMP%\Clipline\upload-payloads`
filename shape. Replay saves write session attribution immediately after the locked ownership
reservation and before MP4 creation, closing the post-save crash window without reopening the
empty-folder race. The quota dialog now says unfavoriting matters only when auto-delete is enabled.

Concurrency regressions now independently prove replay and full-session reservation wait on the
session cleanup lock. The favorite-vs-GC race test pauses inside the production GC wrapper after
the protection check, so removing either production lock makes the test fail. Delete coverage
remains behavioral; the brittle source-string assertion was intentionally not restored.

Verification: `cargo test --workspace` and
`cargo clippy --workspace --all-targets -- -D warnings` both pass.

## Checkpoint (2026-08-30): PR #188 merge blockers

Plan: `docs/superpowers/plans/2026-08-30-pr-188-merge-blockers.md`.

Replay saves now create the session folder and ownership marker under storage's session lock;
full-session recording creates its `.mp4.recording` file under the same lock. Empty-session
cleanup therefore cannot remove either destination between directory creation and the first
cleanup-blocking file. Recorder startup performs its sweep after abandoned-recording recovery,
so metadata-only husks produced by deleting zero-byte recordings disappear in the same run.
Blind sweeps keep evidence-free empty session-shaped folders; cleanup invoked after deleting a
known managed clip may still remove an already-empty session.

Remuxed upload payloads are staged under `%TEMP%\Clipline\upload-payloads`, not beside the source
clip, and every upload prunes abandoned payloads from that shared location. A crashed upload can
no longer keep a session folder alive after delete-local-after-upload; the exact legacy in-session
payload name is also recognized as disposable so existing crash debris is repaired.

Favorites now use a dedicated zero-byte `.clipline-favorite` sidecar. The ownership metadata file
again has one meaning—its existence proves Clipline ownership—so storage no longer parses the
app's JSON schema or depends on `serde_json`, and imported favorites remain unmanaged without an
`owned: false` override. Storage exports the canonical sidecar derivation used by library delete,
rename, poster, and osu! paths; the sidecar table remains a fixed-size array.

Clip mutation synchronization is app-owned and covers GC, favorite/title/file rename, explicit
delete, post-upload delete, and upload-lease acquisition. GC receives one `ClipGcPolicy` per clip,
so favorite protection and kind priority are computed once. A session-folder cleanup error after
the MP4 is gone is diagnostic rather than a failed deletion: GC still reports the deleted clip and
freed bytes, and library deletion logs the path without leaving a ghost card.

Verification: `cargo test --workspace` passes, including device tests on the development machine.
Fresh-cache Clippy passes for `clipline-storage` and `clipline-app`; workspace Clippy also passes
with warnings denied.

## Checkpoint (2026-08-28): PR #188 second-review hardening

Plan: `docs/superpowers/plans/2026-08-28-pr-188-second-review-fixes.md`.

Empty-session cleanup now retries Clipline-owned crash debris instead of preserving it forever:
orphan ownership markers expire after a one-hour recorder safety window, and the exact metadata,
poster, osu! atomic-write, and osu! rename temp/backup shapes are disposable. Arbitrary files,
media temps, recent ownership markers, recordings, and videos remain protected. If folder removal
fails and restoring `clipline-session.json` also fails, that write error now propagates through
sweeps, quota GC, explicit deletion, post-upload deletion, and recorder-startup diagnostics.

File rename clears an imported favorite's `owned: false` only after reading the moved metadata,
so title and file editing are both explicit adoption boundaries as documented. Favorite writes
run in a blocking task instead of waiting on quota GC's clip lock from Tauri's IPC thread. When
favorites alone exceed the quota, GC deliberately avoids futile deletion of other clips; the
quota dialog now identifies favorites as protected and tells the user to unfavorite or raise the
quota. Comments at both recorder paths pin the ownership-marker-before-session-metadata ordering.

Verification: `cargo test --workspace` passes, including device tests on the development machine.
Fresh-cache Clippy passes for `clipline-storage` and `clipline-app`, and workspace Clippy passes
with warnings denied.

## Checkpoint (2026-08-28): PR #188 review hardening

Plan: `docs/superpowers/plans/2026-08-28-pr-188-review-fixes.md`.

Favorites on imported, otherwise unowned MP4s now write `owned: false` into favorite-only
metadata. Storage parses that explicit override, so starring and unstarring an imported file
cannot silently opt it into destructive quota GC; existing metadata without the field remains
owned for compatibility, while title/file rename still deliberately adopts the clip.

Quota GC and favorite/title/file-rename metadata mutations share one process-wide clip lock.
A favorite command therefore either commits before GC's protection check or, if GC won, reports
that the clip disappeared instead of succeeding and recreating an orphan sidecar. Empty-session
cleanup and session attribution writes likewise share one process-wide session lock, and replay
plus full-session paths reserve their ownership marker before writing attribution, closing the
read/unlink stale-restore race without bringing back staging files.

Cleanup suffix matching now uses checked UTF-8 slices; recorder startup sweeps the current media
root before the process-global abandoned-recording guard; and quota enforcement returns directly
from its initial inventory when already under budget, avoiding favorite/kind reads and sorting.

## Checkpoint (2026-08-27): Favorites + kind-ordered auto-delete

Plan: `docs/superpowers/plans/2026-08-27-favorites-and-gc-priority.md`.

**Favorites.** Any local clip can be marked as a favorite from the Review header (star button,
hidden for cloud-only clips), the inline star toggle on each library card (left of the delete
button; outline when off, filled when on), or a card's context menu (`Add to favorites` /
`Remove from favorites`); the **Favorites** chip in the Library filter row isolates them. The
flag lives in the per-clip metadata sidecar (`favorite: bool`,
serde-defaulted and skipped when false, so non-favorite sidecars stay byte-identical), is
serialized into `ClipInfo` for cards/Review, and is set through the new
`set_clip_favorite(path, favorite)` command (returns `{path, favorite}`; the UI patches the
cache in place like rename). Favorites survive renames because the sidecar is read-modify-written
(or moved) by both rename paths.

**Auto-delete priority.** `clipline-storage::enforce_quota_with_policy` now takes a caller-
supplied `priority: Fn(&Path) -> u8` sort key (storage stays neutral; plain `enforce_quota`
delegates with constant priority, and the unused `enforce_quota_with_protection` wrapper is
gone). The app's single shared policy
(`gc::enforce_quota_with_clip_policy`) protects active uploads **and favorites**, and orders
deletion **sessions → replays → trims**, oldest within each kind. The priority closure is
evaluated once per clip up front (decorate-then-sort) so sidecar reads don't run inside the
sort. All three quota-GC call sites
use it: recorder `make_room_for_quota`, the replay-save path (`emit_saved_clip`), and the manual
`recheck_storage_quota`.

Sharp edges:

- GC and favorite/rename metadata writes share one clip-mutation lock, so a successful favorite
  cannot race with deletion or lose a concurrent title update.
- Kind classification falls back to filename inference (`session_`, `_trim_`) for clips whose
  sidecar predates kind tagging, so legacy libraries still drain in the right order.
- The favorite sidecar serializes `title`/`kind` as explicit nulls for clips that never had
  them; harmless, and the round-trip test pins the `favorite` key only appears when true.

Not built: favorites on cloud-only clips (local flag only), a dedicated favorites tab beyond the
filter chip, and per-kind quota GC previews in Settings.

## Checkpoint (2026-08-27): Delete emptied session folders

Deleting a clip already removed its MP4 and sidecars, but the session folder stayed behind with
`clipline-session.json` (and any orphaned leftover metadata). Real libraries can accumulate
hundreds of those empty folders.

User delete, bulk delete, delete-local-after-upload, quota GC, and recorder startup share
`clipline-storage::remove_emptied_session_dir`: when a recorder-named session folder no longer
holds any real media (videos, recordings, in-progress `*.clipline.json` markers, screenshots,
temps, or unrecognized files), leftover clip sidecars and `clipline-session.json` are deleted and
the folder is removed. If a concurrent save already landed new files, `remove_dir` fails and those
files stay. The session metadata is never staged: it is held in memory across `remove_dir` and
written back only if the removal failed and the file is still absent, so a fresh sidecar from a
concurrent save is never clobbered and no `.clipline-removing-*` debris is created. Library
listing does not sweep — it is a read path. The media root, Screenshots, and other non-session
trees are left alone.

## Checkpoint (2026-08-18): Auto-detect newly launched Steam games

Plan: `docs/superpowers/plans/2026-08-17-auto-detect-steam-launches.md`.

The 500 ms detector now falls back to Steam installs: after enabled built-ins and enabled
custom games miss, a visible titled window whose `exe_path` lives under a cached
`steamapps\\common\\...` install dir starts a `replays_only` session under the
session-only identity `steam-{appid}` (never a `custom-` id). `GameIdentity::DiscoveredSteam`
stays configured while both auto-detect flags are on, so it survives detector ticks without
being written to Custom games; the `game-detection` event grew a `discovered_steam: bool`
(no exe_path on the event). The toast `Recording {name}` + `Always add` action persists a
normal custom game through the new `add_discovered_steam_game` command (live
`DetectedGame` rebuild + existing save/dedupe; already-added is a no-op). The manifest-only
`SteamLaunchCatalog` reuses the Detect Games VDF/manifest readers without exe inference and
refreshes at most every 30 s on a Steam-rooted miss only. Built-ins (even disabled plugins,
via the plugin-window skip) and enabled custom games still win. Setting default on;
exclusive fullscreen and other stores remain out of scope.

## Checkpoint (2026-08-17): Stable 1.0.2

Plan: `docs/superpowers/plans/2026-08-17-stable-1.0.2.md`.

Stable 1.0.2 promotes the Nightly 1.0.2 content to the Stable channel with the Stable
update-channel default baked in. It ships everything since Stable 1.0.0: the update-dialog
fixes (#169, #170), install-package default update channel (#172), changelog link (#171),
hidden cloud actions while signed out (#173), the NSIS uninstaller hardening (#174), and the
storage quota sidecar fix with delete-all-managed-media.

**Version policy settled:** one version sequence feeds both channels. Stable never invents a
number — it takes develop's at promotion time — so Nightly ≥ Stable always, and equality is
benign (identical content, per-channel updater manifests). Keeping Stable numerically ahead of
Nightly is structurally impossible with a shared version triple and was the harmful direction
anyway (a Stable-ahead install switching to Nightly sees "no update").

`main` was fast-forwarded to the develop release commit `cae0977a` (branches identical; the
commit only adds the Stable plan doc atop Nightly 1.0.2's recording). Gates for the underlying
code were verified green during the Nightly 1.0.2 cycle, and the Stable action re-ran tests,
Clippy, and WebView2 verification itself.

Published from immutable tag `v1.0.2`
([Stable run 32050866206](https://github.com/dain98/clipline/actions/runs/32050866206)).
The first publish attempt and two reruns hit GitHub API 503s during a platform degradation
(Git Operations degraded performance, 2026-08-17 ~18:00–18:45 UTC); the runbook's
rerun-same-tag path recovered it once the API returned — no version bump or tag movement
needed. `v1.0.2` is GitHub's latest non-prerelease targeting `cae0977a` with exactly seven
assets; the action's public-download byte verification passed and
`/releases/latest/download/latest.json` serves the 1.0.2 manifest built from `main`.

## Checkpoint (2026-08-16): Nightly 1.0.2

Plan: `docs/superpowers/plans/2026-08-16-nightly-1.0.2.md`.

Nightly 1.0.2 ships everything since 1.0.1: the NSIS uninstaller with its replay-ownership and
credential-scope hardening (#174), recording sidecars leaving quota totals plus delete-all-managed
media, the install-package default update channel (#172), the update-dialog changelog link (#171),
and hidden cloud actions while signed out (#173). All four PRs landed with green Ubuntu and Windows
checks.

The WebView2 Fixed Version pin stays at **151.0.4129.86** for x64; re-reviewed during the 1.0.1
cycle earlier today, so `reviewed_on` / `review_due_on` are current through 2026-09-15 and needed
no change.

The release commit advances only the three version strings (Cargo, lockfile, Tauri) and the unticked
release plan from CI-green merge `d1d98208`. The version-bump push to `develop` gets no CI checks
(`ci.yml` runs on `main`/PRs only); gates were verified locally — workspace tests green (32 suites),
warning-denied Clippy clean, and `scripts/verify-webview2-runtime.ps1` passed.

Published from immutable tag `nightly-v1.0.2` at release commit `4e7f2f48`
([Nightly run 31984119935](https://github.com/dain98/clipline/actions/runs/31984119935)). The
rolling [`nightly`](https://github.com/dain98/clipline/releases/tag/nightly) prerelease targets
that commit, exposes exactly seven assets, and the public `latest.json` advertises 1.0.2
installer URLs. The action's public-download verification passed.

## Checkpoint (2026-08-16): Clean Windows NSIS uninstall

Plan: `docs/superpowers/plans/2026-08-16-nsis-uninstaller.md`.

Interactive Add/Remove Programs uninstalls now stop Clipline and run the executable's
`--uninstall-cleanup` path before NSIS removes it. App settings, caches, logs, credentials,
autostart values, FFmpeg staging, and app-owned WebView2 data are removed best-effort. The shared
Evergreen WebView2 runtime is never touched. Silent, passive updater, and `/UPDATE` flows skip the
cleanup prompt.

Recordings remain by default. Opting in deletes only Clipline-owned clips, in-progress recordings,
and their sidecars through the shared storage inventory; foreign files and custom media-directory
roots remain. Both the configured media root and the default fallback root are checked, and a
custom media tree nested below an app-residue folder is protected while surrounding residue is
removed. Replay cleanup requires both the runtime's generated three-number run name and a valid
ownership record whose timestamp and process ID match the run directory and whose Windows process
creation time predates it, persisted credential targets are restricted to Clipline namespaces, and
unreadable media siblings do not block deletion of accessible owned clips. Cleanup planning uses
injected roots in tests, and replay cleanup removes only generated segment files and the ownership
record before removing an empty run directory. It never
broad-deletes the current-user install root, and does not follow media symlinks or reparse points.
The Tauri NSIS bundle reached `makensis` successfully; the local debug build stopped afterward only
because release signing keys were intentionally absent.

## Checkpoint (2026-08-16): Install package decides the default update channel

Fresh installs no longer always start on Nightly. Each release workflow bakes
`CLIPLINE_DEFAULT_UPDATE_CHANNEL` at build time (`nightly.yml` → nightly for both installer
variants, `stable.yml` → stable); `UpdateChannel::install_default()` reads it through `build.rs`
(validated to one of the two values), and `UpdateChannel::default()`/`AppSettings::default()`
follow. Local dev builds keep the Nightly default. A user's saved `update_channel` always wins, and
legacy settings files without the field stay on Nightly, so existing installs are untouched.
`repository_security.rs` pins that both build steps in both workflows bake the matching channel.

## Checkpoint (2026-08-16): Update dialog links the official changelog

The update dialog's truncated inline notes preview (mostly auto-generated Nightly boilerplate) is
gone. A **What's new?** button now opens `https://clipline.cc/changelog` (constant
`CHANGELOG_URL` in `updates.rs`, `open_changelog` command via the existing `open_with_shell`
helper — no new plugin). It sits left of the Install/Not Now pair (`order: -1`; Install stays
first in DOM so it gets initial focus). `UpdateCheckResult.notes` and `updateNotesPreview` were
deleted with it. The install warning hint stays.

## Checkpoint (2026-08-16): Nightly 1.0.1

Plan: `docs/superpowers/plans/2026-08-16-nightly-1.0.1.md`.

Nightly 1.0.1 ships the post-Stable fixes: the update dialog installs the update it shows (not a
later rail payload), Manual Check honors an unsaved channel selection, tray left click opens the
app with the menu kept on right click (#169), and reveal-in-Explorer selects the revealed clip
(#170). Both PRs landed with green Ubuntu and Windows checks.

The WebView2 Fixed Version pin stays at **151.0.4129.86** for x64. The live Fixed Version selector
still names that build. Re-reviewed today; `reviewed_on` / `review_due_on` are current through
2026-09-15.

The release commit advances only Clipline/Tauri version metadata, WebView2 review dates, and the
unticked release plan from CI-green merge `1a839ff4`. The version-bump push to `develop` gets no
CI checks (`ci.yml` runs on `main`/PRs only); gates were verified locally — workspace tests green,
warning-denied Clippy clean after `cargo clean -p clipline-app`, and
`scripts/verify-webview2-runtime.ps1` passed.

Published from immutable tag `nightly-v1.0.1` at release commit `d990884d`
([Nightly run 31965947741](https://github.com/dain98/clipline/actions/runs/31965947741)). The
rolling [`nightly`](https://github.com/dain98/clipline/releases/tag/nightly) prerelease targets
that commit, exposes exactly seven assets, and both `latest.json` and `latest-standalone.json`
advertise 1.0.1 installer URLs. The action's public-download verification passed.

## Checkpoint (2026-08-16): Manual Check honors unsaved channel; tray left click opens app

Two fixes, no plan doc (small same-day bugs):

- **Manual update Check used the saved channel.** Switching Updates from Nightly to Stable (or
  back) and pressing Check still checked the last *saved* channel. `check_for_updates` now takes
  an optional `channel` argument; the Settings button passes the dropdown's live value while
  launch/background checks keep using the saved setting (`resolve_update_channel` in `app.rs`).
  `install_update` takes the same override and the dialog passes `pendingUpdate.channel`, so an
  unsaved-channel install doesn't re-check the stale saved channel and bail with "no update".
- **Tray left click opened the dropdown menu.** Tauri's tray defaults to
  `show_menu_on_left_click(true)` on Windows, so left click showed the menu *and* fired the
  open-window handler. The builder now sets `.show_menu_on_left_click(false)`: left click just
  opens the app; right click is the menu.

Contract tests extended (`ui_contract.rs`): manual check/install must pass the channel, and the
tray must keep the menu off left click.

Review follow-up (Greptile P1 on PR #169): a background `update-available` event replaces the
shared `pendingUpdate` (the rail payload) while a dialog opened from a manual check is still
showing, so Install could re-check the background's channel instead of the displayed one. Install
now targets `updateDialogUpdate` — the update captured when the dialog opened — falling back to
`pendingUpdate`.

## Checkpoint (2026-08-15): First advertised Stable 1.0.0

Plan: `docs/superpowers/plans/2026-08-15-stable-1.0.0.md`.

0.1.57 shipped as a non-prerelease by mistake relative to the intended first Stable number.
Tags are immutable, so this release keeps those bits and publishes **1.0.0** as GitHub Latest.
Nightly follows the same version so the two channels stay on one sequence.

The WebView2 Fixed Version pin stays at **151.0.4129.86** for x64. Re-reviewed with the 0.1.57
release the same day; `reviewed_on` / `review_due_on` remain 2026-08-15 / 2026-09-14.

Published from tags `v1.0.0` and `nightly-v1.0.0` at release commit `24f574ac`
([Stable run 31907587917](https://github.com/dain98/clipline/actions/runs/31907587917),
[Nightly run 31907588294](https://github.com/dain98/clipline/actions/runs/31907588294)).
[`v1.0.0`](https://github.com/dain98/clipline/releases/tag/v1.0.0) is GitHub's latest
non-prerelease. The rolling [`nightly`](https://github.com/dain98/clipline/releases/tag/nightly)
prerelease targets the same commit. Each release exposes exactly seven assets. Both actions'
public-download verification passed.

After Latest moved to 1.0.0, the GitHub `v0.1.57` release was marked prerelease so it is no
longer advertised as Stable. The `v0.1.57` git tag stays as an audit marker.

The 1.0.0 push also started main CI. Ubuntu sat on **Install ffprobe** (`apt-get update` /
`apt-get install ffmpeg`) for over an hour; that run was cancelled. `.github/workflows/ci.yml`
now gives that step `timeout-minutes: 5` so a wedged apt mirror cannot hold the job for the
default six-hour job timeout.

## Checkpoint (2026-08-15): First Stable 0.1.57

Plan: `docs/superpowers/plans/2026-08-15-stable-0.1.57.md`.

0.1.57 is the first non-prerelease. It publishes the Stable channel picker (#168) on top of
Nightly 0.1.56. Nightly stays the default; Settings → Updates now keeps a persisted `"stable"`
choice.

The WebView2 Fixed Version pin stays at **151.0.4129.86** for x64. The official Fixed Version
selector still names that build; Runtime 152 has not replaced it. Re-reviewed today;
`reviewed_on` / `review_due_on` are current through 2026-09-14.

The release commit advances only Clipline/Tauri version metadata, WebView2 review dates, this
handoff, and the unticked release plan from CI-green merge `283d381`.

Published from tags `v0.1.57` and `nightly-v0.1.57` at release commit `39e9e395`
([Stable run 31905275253](https://github.com/dain98/clipline/actions/runs/31905275253),
[Nightly run 31905275477](https://github.com/dain98/clipline/actions/runs/31905275477)).
`main` and `develop` both point at that commit. [`v0.1.57`](https://github.com/dain98/clipline/releases/tag/v0.1.57)
is GitHub's latest non-prerelease; `/releases/latest/download/latest.json` matches the
`v0.1.57` asset byte-for-byte. The rolling
[`nightly`](https://github.com/dain98/clipline/releases/tag/nightly) prerelease targets the
same commit. Each release exposes exactly seven assets: both installers, both `.sig` files,
`latest.json`, `latest-standalone.json`, and `release-notes-0.1.57.md`. Both actions' public-download
verification passed — published bytes match the staged build.

## Checkpoint (2026-08-15): Stable update channel

Plan: `docs/superpowers/plans/2026-08-15-first-stable-release.md`.

Settings → General → Updates now offers **Stable** next to Nightly. The compile-time gate
`STABLE_CHANNEL_ENABLED` is on; persisted `"stable"` is kept instead of being repaired back to
Nightly. The default channel is still Nightly.

Stable publishes from immutable `v<version>` tags on `main` through `.github/workflows/stable.yml`.
The updater endpoint is GitHub `/releases/latest/download/latest.json` (standalone:
`latest-standalone.json`). The first Stable binary will be 0.1.57 so it does not collide with the
already-shipped Nightly 0.1.56 bits. `docs/release.workflow.yml` stays the unused SignPath
Authenticode template.

## Checkpoint (2026-08-14): Nightly 0.1.56

Plan: `docs/superpowers/plans/2026-08-14-nightly-0.1.56.md`.

Nightly 0.1.56 publishes the hotkey-capture fixes (#164), replay buffer indicator glow (#165),
review header filename (#166), and clip toggle labels (#167) on top of Nightly 0.1.55.

The WebView2 Fixed Version pin advances to **151.0.4129.86** for x64 — the live Fixed Version
selector moved off 151.0.4129.78. Its exact official CAB URL, 307,117,094-byte size, and SHA-256
`b62fc1e3…2fac68` are pinned in `webview2-fixed-runtime.json`; both standalone paths in
`tauri.standalone.conf.json` were rotated together. Re-reviewed today; `reviewed_on` /
`review_due_on` are current through 2026-09-13.

The release commit advances only Clipline/Tauri version metadata, WebView2 release-input metadata
and paths, this handoff, and the unticked release plan from CI-green merge `25e9d2a4`.

Published from tag `nightly-v0.1.56` at release commit `457f92f1`
([run 31848301930](https://github.com/dain98/clipline/actions/runs/31848301930)). The rolling
[`nightly`](https://github.com/dain98/clipline/releases/tag/nightly) prerelease targets that commit
and exposes exactly seven assets: both installers, both `.sig` files, `latest.json`,
`latest-standalone.json`, and `release-notes-0.1.56.md`. The action's own public-download
verification passed — published bytes match the staged build.

## Checkpoint (2026-08-14): Clip toggle shows Clip / Close

Plan: `docs/superpowers/plans/2026-08-14-clip-toggle-labels.md`.

The below-timeline scissors control was icon-only, so people did not recognize it as Clip. It now
shows **Clip** to the left of the scissors when idle, and **Close** to the left of the scissors
while clip mode is on. The export row still reads **Create Clip** after entering clip mode; the
toggle is text-then-icon so the two scissors buttons do not look like duplicates.

## Checkpoint (2026-08-14): Review header no longer leaks folder names

The review player's meta line (`#pmeta`, under the clip title) used to append the clip's full
file path, so streaming the app on Discord exposed every folder name in the path. All three
assignments (open, rename, `loadedmetadata` refresh) now render `PlayerCore.clipFileLabel(clip)` —
the recorded file name, falling back to the final path segment. A `ui_contract.rs` test pins every
`#pmeta` assignment to `clipFileLabel` and forbids `.path}` interpolation; a `player_core.rs` test
covers the pure function (name preference, `\\?\` device paths, mixed separators).

## Checkpoint (2026-08-14): Hotkey capture no longer fires the live bind

Plan: `docs/superpowers/plans/2026-08-14-hotkey-capture-suppresses-actions.md`.

Swapping binds without hitting Save first used to save a replay (or bookmark, or toggle
recording). The Settings fields are a draft; the OS shortcut and the low-level hook kept the last
saved Save Replay key live. Function keys are worse: `RegisterHotKey` swallows the press, so the
Bookmark field may never see the key being assigned.

While a Settings or first-run hotkey field is focused, the hook does not dispatch and OS global
shortcuts are unregistered so the key reaches the recorder. Pause lasts until blur — including after
"Ready to save." — so a second press in the same field is still a rebind. Mouse binds on an unfocused
field only arm capture (the press that focuses cannot have paused yet). Tray-close and
`frontend_ready` resume, so a destroyed window cannot leave Save Replay dead. Unsaved drafts still
do not go live; only capture is paused. If OS shortcut sync fails, the pause flag rolls back so the
UI can retry instead of leaving actions suppressed.

## Checkpoint (2026-08-13): Nightly 0.1.55

Plan: `docs/superpowers/plans/2026-08-13-nightly-0.1.55.md`.

Nightly 0.1.55 publishes the League Replay gate, Library LoL Type search tokens, and header stats
wrap (**#163**) on top of Nightly 0.1.54.

The WebView2 Fixed Version pin stays at **151.0.4129.78** for x64. Runtime 151 is still the current
stable major — Runtime 152 begins the two-week cadence on 2026-08-24 — and the official Fixed
Version selector still names 151.0.4129.78. The pin was re-reviewed today; `reviewed_on` /
`review_due_on` are current through 2026-09-12.

The release commit advances only Clipline/Tauri version metadata, WebView2 review dates, this
handoff, and the unticked release plan from CI-green merge `0d3e5b5b`.

Published from tag `nightly-v0.1.55` at release commit `b7eab010`
([run 31674374256](https://github.com/dain98/clipline/actions/runs/31674374256)). The rolling
[`nightly`](https://github.com/dain98/clipline/releases/tag/nightly) prerelease targets that commit
and exposes exactly seven assets: both installers, both `.sig` files, `latest.json`,
`latest-standalone.json`, and `release-notes-0.1.55.md`. The action's own public-download
verification passed — published bytes match the staged build.

## Checkpoint (2026-08-12): League Replay gate, Library stats wrap, LoL Type search

Plan: `docs/superpowers/plans/2026-08-12-league-replay-and-library-search.md`.

League client replays (`.rofl` on `League of Legends.exe`'s command line) are their own game type.
Settings → League → Record game types now includes **Replay** (default on). The automatic gate
prefers that command-line signal over LCU `gameData.queue.id`, so a ranked replay is skipped or
recorded as Replay rather than Ranked Solo/Duo. The poller emits `Queue(Replay)` immediately so
the session sidecar is tagged even when Live Client Data never comes up.

Library search no longer has a Game type dropdown. Type or choose **`LoL Type:`** in the search
bar (Discord-style chip + suggestion list) to filter Ranked, ARAM, Replay, and the rest. The
header clip count and storage figures wrap as whole phrases (`18 of 18` / `25.2 GB / 100 GB`)
instead of splitting mid-token when the window is narrow.

## Checkpoint (2026-08-12): Nightly 0.1.54

Plan: `docs/superpowers/plans/2026-08-12-nightly-0.1.54.md`.

Nightly 0.1.54 publishes the waiting-update rail button (**#161**) and library context-menu Select
(**#162**) on top of Nightly 0.1.53.

The WebView2 Fixed Version pin stays at **151.0.4129.78** for x64. Runtime 151 is still the current
stable major — Runtime 152 begins the two-week cadence on 2026-08-24 — and the official Fixed
Version selector still names 151.0.4129.78. The pin was re-reviewed today; `reviewed_on` /
`review_due_on` were already current through 2026-09-11.

The release commit advances only Clipline/Tauri version metadata, this handoff, and the unticked
release plan from CI-green merge `902a14ea`. Published from tag `nightly-v0.1.54` at release commit
`7ab06487` ([rolling nightly](https://github.com/dain98/clipline/releases/tag/nightly)); seven
assets, public-download verification passed.

## Checkpoint (2026-08-11): User bookmark hotkey

Plan: `docs/superpowers/plans/2026-08-11-user-bookmark-hotkey.md`.

**A bookmark is not a `GameEvent`.** `GameEvent.game_id` is a four-game enum, so reusing it for a
user-placed marker would mean inventing a game identity for someone recording a custom game or
nothing in particular. Bookmarks therefore get their own `bookmarks: Vec<ClipBookmark>` array on
`ClipMarkers` (serde-defaulted and skipped when empty, so old sidecars read and bookmark-free clips
are byte-identical), owned by `MarkerLog` so they inherit its pruning and clip-window re-basing for
free. `ClipBookmark` is a struct, not a bare `f64`, so an optional label can be added later without
a sidecar migration.

The whole review UI came free because it is generic: pins, overview ticks, the marker count,
prev/next-marker navigation, drag snapping and the library "marked" filter all key on
`{t_s, kind}` → category → glyph/color. Bookmarks are mapped into marker shape in exactly one place
(`clipMarkers()` in `app-core.js`, via the pure `PlayerCore.withBookmarks`) and every surface picked
them up. They are merged **past** `reviewTimelineMarkers` on purpose: that filter keys on
game-marker categories and is gated on per-game review settings, so filtering bookmarks through it
would hide them on a clip with no detected game.

Sharp edges worth remembering:

- Three Rust gates silently drop non-review markers (`service.rs` intake, `write_marker_sidecar`,
  `library.rs::filter_review_markers`). A bookmark that is not exempted at every one of them
  vanishes without an error. `write_marker_sidecar`'s early-return content guard also had to count
  bookmarks, or a bookmark-only session would write no sidecar at all.
- `Cmd::Bookmark` carries `pressed_at: Instant`, not "now": the recorder loop drains commands
  between capture steps, so stamping the offset on receipt would smear the marker by a frame or
  more. It converts against `recording_t0`, the same origin game markers use. The stamp is taken
  in `HookState::on_key_down` (carried through the channel as `HookTrigger`) rather than by the
  dispatch thread — that thread also runs Save Replay, so it can be seconds behind the press.
- **The confirmation must not name an offset the user cannot find again.** `BookmarkAdded` carries
  both `t_s` (recorder-wide, the marker log's origin) and `session_t_s` (re-based on the full
  session's start, which is what review will show). The UI prints a time only for the second: a
  replay bookmark has no knowable clip offset until a save window is chosen, so it says just
  "bookmarked". `Recorder::full_session_start_s()` exposes the same anchor `FullSessionSummary`
  reports, so the toast and the sidecar agree.
- `RuntimeState::send` returns whether the recorder *received* the command. It used to discard the
  `Sender::send` result, so a stopped recorder thread whose `tx` had not been cleared yet reported
  success and the bookmark path suppressed its own error while no event, sound, or marker followed.
- **The `F7` default cannot be allowed to steal an existing keybind.** `bookmark_hotkey` is
  `Option<String>` defaulting to `Some("F7")`, and `load_from_object` distinguishes *absent* (file
  predates the feature → apply the default, dropped if it collides with any existing binding) from
  *present-but-null/blank* (the user cleared it → stays unbound). Without the absent/null
  distinction, clearing the field in Settings would be undone by the default on the next load.
- Registration is hook-only, like the recording toggle. The Tauri global-shortcut handler assumes
  Save Replay, so adding bookmarks there would have needed per-action shortcut matching.
- rodio is built `default-features = false, features = ["vorbis"]`, so the confirmation sound had to
  be Ogg Vorbis — a WAV would have needed a new feature and dep. `bookmark.ogg` is a 130 ms
  two-tone blip, quieter than `soundeffect.ogg` so the two are not mistaken for each other.
  Regenerate or replace it with:

  ```sh
  ffmpeg -y -f lavfi -i "sine=frequency=1244.5:duration=0.055,volume=0.45" \
    -f lavfi -i "sine=frequency=1864.7:duration=0.075,volume=0.38" \
    -filter_complex "[0:a]afade=t=out:st=0.04:d=0.015[a0];[1:a]adelay=55|55,afade=t=in:d=0.008,afade=t=out:st=0.05:d=0.025[a1];[a0][a1]amix=inputs=2:normalize=0,aformat=sample_rates=48000:channel_layouts=mono" \
    -c:a libvorbis -q:a 3 bookmark.ogg
  ```

Not built: placing or deleting bookmarks from the review timeline, bookmarks in the game-event
rail, labels, and chapter-marker export.

## Checkpoint (2026-08-12): Nightly 0.1.53

Plan: `docs/superpowers/plans/2026-08-12-nightly-0.1.53.md`.

Nightly 0.1.53 publishes the user bookmark hotkey (**#160**) on top of Nightly 0.1.52. It is the
only change in the release; nothing else landed on `develop` since 0.1.52.

The WebView2 Fixed Version pin stays at **151.0.4129.78** for x64. Runtime 151 is still the current
stable major — Runtime 152 begins the two-week cadence on 2026-08-24 — so the re-review moved only
`reviewed_on` / `review_due_on`, current through 2026-09-11.

The release commit advances only Clipline/Tauri version metadata, the WebView2 review dates, this
handoff, and the unticked release plan from CI-green merge `9f3bcb42`.

Published from tag `nightly-v0.1.53` at release commit `ee8d86a6`
([run 31567569306](https://github.com/dain98/clipline/actions/runs/31567569306)). The rolling
[`nightly`](https://github.com/dain98/clipline/releases/tag/nightly) prerelease targets that commit
and exposes exactly seven assets: both installers, both `.sig` files, `latest.json`,
`latest-standalone.json`, and `release-notes-0.1.53.md`. The action's own public-download
verification passed — published bytes match the staged build.

## Checkpoint (2026-08-11): Nightly 0.1.52

Plan: `docs/superpowers/plans/2026-08-11-nightly-0.1.52.md`.

Nightly 0.1.52 publishes the merged storage-full fix (**#152**), League game-type recording
controls (**#153**), League review visuals (**#157**), hardware encoder validation (**#158**),
and trim playback boundary fix (**#159**) on top of Nightly 0.1.51.

The live Microsoft Fixed Version selector advanced to **151.0.4129.78** for x64. Its exact
official CAB URL, byte size, and SHA-256 are pinned in `webview2-fixed-runtime.json`; both
standalone Tauri paths now name the same runtime. The review is current through 2026-09-10.

The release commit advances only Clipline/Tauri version metadata, WebView2 release-input metadata
and paths, this handoff, and the unticked release plan from CI-green merge `993681bc`. Publication
and public-asset verification are recorded after the Nightly Release action finishes.

## Checkpoint (2026-08-10): MFT hardware encoder validation

Plan: `docs/superpowers/plans/2026-08-10-mft-hardware-encoder-validation.md`.

**A registered hardware MFT is not a working one.** On Intel Alder Lake-N (N97 / UHD Graphics,
driver 32.0.101.7082) the vendor H.264 encoder MFT enumerates, opens, and accepts its first
frame — then fails frame 1 with `E_UNEXPECTED` (`0x8000FFFF`). `mft_probe::enumerate()` reported
it from registration alone, `merit()` ranks MFT above FFmpeg for the same backend+codec, and
`select_encoder` only falls back on *open* failure, so recording died with
`recording: encoder failed: Catastrophic failure (0x8000FFFF)` on a machine that had four
working encoders. The same silicon encodes H.264 fine through oneVPL (`h264_qsv`): this is the
Media Foundation encoder specifically, not Quick Sync as such.

Hardware backends now prove themselves before being advertised, the discipline the FFmpeg probe
already applied and documented. `mft_probe::enumerate()` filters `enumerate_registered()` through
`probe::retain_encodable_hardware` using `mft::hardware_backend_can_encode`: a hardware D3D11
device, 640x360 (the FFmpeg probe's size — AMF rejects tiny resolutions), `HARDWARE_PROBE_FRAMES`
= 8 frames, a drain, and at least one packet. **One frame is not enough** — an async MFT banks the
first `ProcessInput` against its NeedInput credit and returns `Ok` without encoding, so a
single-frame probe passes on a broken encoder. Every failure path reports "unusable" rather than
an error; probing must never fail startup. Software tiers are exempt (`MfSoftware` is the inbox
last resort and driver-independent), mirroring `requires_test_encode` exempting SvtAv1.

The filtering logic (`EncoderBackend::is_hardware`, `retain_encodable_hardware`) lives in the
neutral `probe.rs` and is unit-tested with a stub validator on both CI OSes;
`enumerate_with_validator` is the injection seam. Two device tests built encoders with
`encoder_backend: None`, which takes the first *registered* MFT — both were already failing on
this hardware before the change (verified by stashing it) and now gate on a validated backend and
encode with it explicitly: `mft.rs::encodes_synthetic_frames_to_keyframed_avcc` and
`wgc.rs::real_engines_on_one_clock_produce_a_synced_timeline`.

Verified end to end: `encoder_selected` moved from `api=Mft backend=QuickSync` to
`api=Ffmpeg backend=QuickSync` and recording succeeds. Full workspace suite green
(clipline-capture 250/250) and fresh-cache warning-denied Clippy clean.

**Two gaps this change deliberately leaves open.** `select_encoder` still only downgrades on open
failure, so an encoder that dies after opening aborts the recording instead of falling through —
worth fixing now that we know registered MFTs fail late. And `available_encoder_options` dedupes
by `(backend, codec)` while ignoring `api` (`service.rs`), so a working FFmpeg-tier encoder
collapses into the same Settings entry as its MFT twin and cannot be chosen independently.

## Checkpoint (2026-08-10): League game-type recording gate

Plan: `docs/superpowers/plans/2026-08-10-league-game-type-recording-gate.md`.

Users can now choose which League game types are recorded automatically (Settings → League
plugin → **Record game types**): per-category toggles for Ranked Solo/Duo, Ranked Flex, Normal,
ARAM, Arena, Custom, Other, plus an Unknown policy for lookup failures — all defaulting to
record so upgrades keep current behavior. Manual session recording (button or hotkey) always
bypasses the gate.

At game detection, the runtime tears the previous recorder down immediately, runs one bounded
LCU queue lookup (`LcuClient` lockfile path, connect 1 s / read 2 s / total 2 s) on a dedicated
thread, and defers the replacement spawn until the verdict. The per-detection
`Pending/Allowed/Denied` state is consulted by every automatic start path (detection,
settings-save restart, autostart resume), so a save while pending/denied cannot sneak a recorder
up; verdicts evaluate the settings current at resolution time, so mid-lookup toggle changes are
honored. A denied game emits a skip notice; the poller's existing in-match enrichment is
unchanged for allowed games.

Gate tests use a held-open resolver seam: immediate teardown while pending, deferred
Allowed-spawn, Denied-skip, unknown policy both ways, save-while-pending/denied, mid-lookup
toggle flip, manual bypass/stop, non-League and all-record bypasses, same-window re-detection
without re-kick, exit clearing the verdict, and a missing-lockfile lookup resolving to Unknown.
Settings defaults, backward-compatible load, and persistence round-trip are covered in
`settings/tests.rs`; `tests/ui_contract.rs` guards the settings-tab wiring. The 116 ui-contract
tests, 590 app tests, full workspace suite, fresh-cache changed-crate Clippy, and
warning-denied workspace Clippy all pass.

PR #153 review follow-up (Bugbot + Codex): the rail `start_recording` path now goes through the
gate predicate too; a settings save that drops the active game clears its gate verdict and is
allowed to resume the primary-monitor recorder; the gate factory race no longer panics the
detector thread (falls back to immediate start); an allowed verdict no longer restarts a manual
session that began while the lookup was pending; and a stopped status is published whenever the
gate tears the recorder down with no replacement, so the rail cannot stick on a stale
"recording" state.

## Checkpoint (2026-08-10): quota-full dialog ReferenceError fix

User hit `ReferenceError: updateStorageQuotaUsage is not defined` after the "storage quota
full" dialog appeared. Root cause: `bootstrap.mjs` imports `main.js` as an ES module, so its
top-level functions are module-scoped; classic scripts `app-core.js` and `settings.js` called
`updateStorageQuotaUsage`/`showStorageQuotaFull` as globals — which only breaks on the
quota-full path (`refreshStorage` while blocked, rail toggles while blocked). Fix: moved both
functions into `app-core.js` (classic global scope, next to the `storageQuotaBlocked`/
`storageQuotaState` vars they mutate); `main.js` keeps the `storage-quota-*` listeners and
dialog DOM wiring. `tests/ui_contract.rs` now asserts the mutators live in `app-core.js` and
not `main.js` so this class of bug can't return. Note: `main_js()` in the tests concatenates
all UI scripts — negative file-scope checks must use `read_ui_js("main.js")`.

## Checkpoint (2026-08-10): Nightly 0.1.51

Plan: `docs/superpowers/plans/2026-08-10-nightly-0.1.51.md`.

Nightly 0.1.51 publishes the merged optional disk-quota auto-delete toggle (**#150**) and pink
theme (**#151**) on top of automated Nightly 0.1.50.

User-visible highlights:

- Settings → Storage adds opt-in **Auto-delete oldest clips** (off by default). When enabled,
  oldest managed clips are deleted to free room before the durable quota-full lock; active
  recordings and in-progress uploads stay protected, and Library refreshes after background GC.
- Appearance gains a pink theme with legible accent fills on pink surfaces.

The Microsoft WebView2 Fixed Version page still lists **151.0.4129.59** as the current Fixed
Version Runtime x64 payload. The pinned CAB URL, size, and SHA-256 remain unchanged; only the
required review dates were refreshed for this release (`reviewed_on` 2026-08-10,
`review_due_on` 2026-09-09).

The release commit advances only Clipline/Tauri version metadata, WebView2 review dates, this
handoff, and the release plan/docs from the CI-green merge `e2caa2cb`. Publication and
downloaded-asset hashes are filled in after the Nightly Release action finishes.

## Checkpoint (2026-08-09): Nightly 0.1.50

Plans: `docs/superpowers/plans/2026-08-09-nightly-0.1.49-recovery.md`,
`docs/superpowers/plans/2026-08-09-nightly-0.1.50-recovery.md`, and
`docs/superpowers/plans/2026-08-09-nightly-publish-gh-repo.md`.

The first tag-triggered Nightly attempts failed safely and never replaced rolling `nightly`
0.1.47:

- `nightly-v0.1.48` failed in Tauri's legacy Windows PowerShell process because
  `Get-FileHash` was unavailable. PR #147 replaced those verifier calls with a local .NET
  SHA-256 helper.
- `nightly-v0.1.49` built and signed both installers, but optional
  `gh api .../releases/generate-notes` returned HTTP 403 under the read-only build job and left
  `$LASTEXITCODE = 1`, so the otherwise-successful prepare step exited failed. PR #148 clears
  that native status after the fallback notes path and parameterizes the runbook tag example.
- `nightly-v0.1.50` proved both prior fixes: the build job completed and uploaded the seven-asset
  transaction. Publish then failed immediately because the artifact-only publish job has no
  checkout, so `gh release create` probed `.git` and exited with `not a git repository`. Rolling
  `nightly` still pointed at 0.1.47.

Recovery kept the immutable `nightly-v0.1.48`, `nightly-v0.1.49`, and `nightly-v0.1.50` tags in
place. The verified CI artifact from run
[31337524736](https://github.com/dain98/clipline/actions/runs/31337524736) was published through
the same draft-then-promote transaction, and the publish job now sets `GH_REPO` so future
automated runs do not need a checkout just to satisfy `gh`.

**Published** on the rolling `nightly` prerelease from `develop` commit `9c97ed92`. The `nightly`
tag and release both resolve to full commit `9c97ed92769a42709e8d6f1f3d9d9a77520a2b83`. All seven
public assets were downloaded again and matched the staged SHA-256 digests.

| asset | bytes | sha256 |
| --- | ---: | --- |
| `Clipline_0.1.50_x64-setup.exe` | 9,835,029 | `93da100b7ee592aa2e8ad65da99d01d12e10589e30acd0d7be3506f3a7fc5001` |
| `Clipline_0.1.50_x64-setup.exe.sig` | 420 | `4a25bdd760606b57617342729efcdac120e2f310b1685370884b66d6e3367d21` |
| `Clipline_0.1.50_x64-standalone-setup.exe` | 282,795,355 | `5a5cb5558a722a923992a012cc03437470301b6c55526e59d4a4671f50e4b097` |
| `Clipline_0.1.50_x64-standalone-setup.exe.sig` | 436 | `d52d8aa6fbd9b6cb90724b1b690f0422cfd9ce7e40951b5d3e0e18252a8b11ac` |
| `latest.json` | 916 | `2f83d29bbc51dc3ce0a2fb6e9cd1365faef19f5f6e5602204afb0defaf59d198` |
| `latest-standalone.json` | 943 | `8b39e8931c39fb075f2874b671da27b9c5c54e48190afe7b45577f03a7d8027b` |
| `release-notes-0.1.50.md` | 222 | `bfb6e9f0b657c983a5b5dd0ac21e6d640ed8e306c1a63a14090ce2761175ee8d` |

Both downloaded manifests parse as version 0.1.50 and point at the rolling `nightly` asset URLs.

---

## Checkpoint (2026-08-10): optional auto-delete when over quota

Plan: `docs/superpowers/plans/2026-08-10-optional-auto-delete-over-quota.md`.

Saved-media quota remains non-destructive by default. Settings → Storage now exposes
`auto_delete_when_over_quota` (off by default). When enabled, Clipline restores oldest-first
managed-clip cleanup before locking recording: replay saves, full-session reserves, and
quota rechecks call `clipline-storage::enforce_quota(_with_protection)` to free room, while
active recordings and in-progress uploads stay protected. If cleanup still cannot make room,
the existing durable quota-full lock still applies. Background full-session cleanup refreshes
the cached library baseline and emits `LibraryChanged` so the Library drops deleted clips;
emptied session folders also remove `clipline-session.json`; GC skips sidecar deletion when
the inventoried MP4 has already vanished (rename/delete race) and drops those bytes from the
running total; directory symlinks/junctions under the media root are ignored; collectors share
a process-wide lock so overlapping recorder generations cannot over-delete; partial GC failures
still refresh the Library when bytes dropped. First-run / Storage copy and `ddoc.md` describe
the opt-in instead of claiming clips are never removed automatically.

Validation: focused quota/settings/UI-contract tests pass; Settings toggle confirmed in the
local debug build.

---

## Checkpoint (2026-08-09): Tag-triggered Nightly releases

Plan: `docs/superpowers/plans/2026-08-09-tag-triggered-nightly-releases.md`.

Pushing an immutable `nightly-v<version>` tag now triggers `.github/workflows/nightly.yml`. The
workflow requires the tag, Cargo package, lockfile, and Tauri versions to agree and requires the
tagged commit to belong to `develop`. It rejects version regressions, then runs the full workspace
suite and warning-denied Clippy before building anything for publication.

The regular installer is preserved before the workflow stages standalone-only inputs. WebView2
151.0.4129.59's exact official CAB URL, size, and SHA-256 now live in the reviewed runtime
manifest, with a transactional staging script matching the existing FFmpeg trust boundary. The
standalone installer is renamed and re-signed under its final filename, and one helper produces
the two rolling updater manifests and generated release notes.

Publication uses a draft `nightly-staging-<run>-<attempt>` release as the complete seven-asset
transaction. Only after its asset set is confirmed does the workflow replace the rolling
`nightly` release and tag. It then redownloads every public asset and compares its SHA-256 with the
staged bytes. The existing updater URL and updater signing key remain unchanged.

---

## Checkpoint (2026-08-09): Nightly 0.1.47

Plan: `docs/superpowers/plans/2026-08-09-nightly-0.1.47.md` (`a45891b`).

Nightly 0.1.47 adds saved full-session recording controls with two optional global hotkeys, an
honest unified capture-target rail, League game-type labels and Library filtering, automatic Cloud
share-link copying and matching Review-to-Cloud handoff, adaptive GB clip sizes, exact custom-game
deduplication, and correct audio timing for recordings started mid-stream.

PR #143 merged to `develop` at `d68643c5` after green Ubuntu and Windows checks. Microsoft's
current WebView2 release documentation still lists Runtime 151 as the current line and
151.0.4126.0 as its compatibility floor. The pinned standalone payload remains the later
151.0.4129.59 x64 Fixed Version runtime and was re-reviewed for this release on 2026-08-09.

The release commit advances only Clipline/Tauri version metadata, WebView2 review dates, this
handoff, and the release plan from the CI-green merge. Publication and downloaded-asset hashes are
recorded here after all signed assets are independently verified.

**Published** on the rolling `nightly` prerelease from `develop` commit `160ade7`. The `nightly`
tag and release both resolve to full commit `160ade7d9b8d75a3b3dfe951a3d5a44023ae7895`. All seven
public assets were downloaded again and matched both the staged SHA-256 digest and GitHub's
reported digest.

| asset | bytes | sha256 |
| --- | ---: | --- |
| `Clipline_0.1.47_x64-setup.exe` | 9,859,465 | `6efa2d61beb2c395de9fda22924b8ebc887c7570a4ee4d20db80d1cab84d641f` |
| `Clipline_0.1.47_x64-setup.exe.sig` | 420 | `05f4ca116e4e4ff5492951e5aec892eeeaab3ecca09c75eea91ee7cbe972045a` |
| `Clipline_0.1.47_x64-standalone-setup.exe` | 282,800,457 | `1a14ef5f0fb17d39b7397f7a1cb39848b58130db2ea80c2a0b3d11967e1bb956` |
| `Clipline_0.1.47_x64-standalone-setup.exe.sig` | 436 | `205fc883ccc4c82c7ba939ff560d3710953cfc402624726ab1c5824609802547` |
| `latest.json` | 1,238 | `52fac40b52e612fadb8e7c361a2275e8b79bef3f14cf41d6d39e6a612dcac680` |
| `latest-standalone.json` | 1,265 | `b9d991368d22e9e06e1590b69372a74c7fb361859ec1a1042d94bad0a406a880` |
| `release-notes-0.1.47.md` | 3,067 | `50324154c1f055ea727d227f438a862dfeaf276c9df4b4fe7c9e1da1f3fcf287` |

Both downloaded manifests parse as version 0.1.47, point at their expected rolling release URLs,
and contain the exact downloaded sidecar signatures. Both downloaded installers verify under the
updater public key compiled into Clipline; both crossed installer/signature pairs are rejected.
The regular installer passes the ≤25 MiB slim-core gate without standalone-only resources, while
archive inspection confirms that the standalone contains its pinned FFmpeg and WebView2 payloads.

---

## Checkpoint (2026-08-08): PR #143 review hardening

Plan: `docs/superpowers/plans/2026-08-08-pr-143-review-fixes.md` (`e237ddd`).

The manual full-session controls now preserve the games-only capture policy: stopping a session
returns an otherwise-idle recorder to Waiting, quota-blocked starts do not arm a future surprise
session, and the UI updates optimistically so a quick second click cannot stop a start that still
looks inactive. The established quota-full policy remains deliberate: Clipline disables recording
and replay capture together until storage is freed or the quota is raised.

The unified capture-target rail now glows only while frames are actually being captured. Waiting
has a distinct neutral treatment, and unchanged monitor, region, or game icons are no longer
rebuilt every recorder-status tick. League game-type filter options are likewise rebuilt only when
the available categories change.

Custom-game normalization now removes only exact match-rule duplicates, preserving intentional
same-executable rules with different paths or title filters. A disabled built-in game may still be
captured through an explicit custom rule, without the repeated plugin scan in the detection loop.

League queue enrichment now runs outside the one-second event poller, retries transient startup
failures, ignores stale results from earlier matches, and accepts negative LCU queue IDs as Custom.
Cloud upload completion uses Clipline's native clipboard path so background uploads can copy their
share URL without WebView focus. Clipboard failure is notice-level, and local-file deletion closes
Review or switches to Cloud only when the uploaded clip is still the one being reviewed.

The full workspace suite, warning-denied workspace Clippy, JavaScript syntax checks, focused UI
contracts, and repository security tests are green.

---

## Checkpoint (2026-08-08): Unified capture-target rail control

Plan: `docs/superpowers/plans/2026-08-08-capture-target-rail-control.md` (`bbd0d54`).

The separate captured-game icon and replay-buffer rail row are now one 40px source control. It
shows the active supported/custom game's icon, or a compact monitor/selected-region fallback for
the saved capture target. The existing buffer action now lives on that icon: an active buffer gets
a blue ring/glow, while an off or quota-blocked buffer is darkened. Existing tooltips, encoder
readiness detail, waiting state, quota recovery, and accessible pressed/disabled labels remain on
the unified button.

The focused UI contract and JavaScript syntax checks are green.

---

## Checkpoint (2026-08-08): Active game icon state replay

Plan: `docs/superpowers/plans/2026-08-08-active-game-state-replay.md` (`6d95526`).

When the main WebView was recreated while the same game remained active, the replacement UI could
miss the unchanged game-detection event and hide the captured-game icon. `frontend_ready` now
replays the current game-detection snapshot beside the existing durable recorder and quota state.
A focused runtime-state regression covers reconstruction of the active game's frontend payload.

---

## Checkpoint (2026-08-08): Mid-stream manual recording origin

Plan: `docs/superpowers/plans/2026-08-08-manual-full-session-origin.md` (`3d93050`).

Starting a manual full-session recording while the replay buffer was already inside a GOP could
retain an Opus packet beginning just before the new file's first video keyframe. Finalization then
rejected that packet with `media sample timestamp precedes recording origin` and preserved a
recoverable `.mp4.recording` file instead of producing the finished session.

The full-session writer now reuses the replay exporter's origin-aware audio selection. It discards
only samples before the first recorded GOP origin and preserves all later audio/video. A focused
fixture starts recording midway through an active, audio-straddled GOP and verifies the session
summary and finalized MP4. The full workspace suite, warning-denied workspace Clippy, fresh-cache
capture-crate Clippy, and post-clean focused regression are green.

---

## Checkpoint (2026-08-08): Manual recording control and honest rail state

Plans: `docs/superpowers/plans/2026-08-08-recording-toggle-hotkey.md` (`89645d5`, refined by
`32b4ab5` and `00e0593`).

Settings > Hotkeys now offers two optional system-wide Start / Stop recording shortcuts. They
accept the same function, modified keyboard, and mouse inputs as Save Replay, reject duplicate and
cross-action bindings, and remain unset by default for existing and new users. Save Replay and
recording each own their capture-status message, so feedback stays beneath the field being edited.
The shared low-level hook dispatches the two actions distinctly, including while Clipline is
tray-hidden.

Record now means a real saved full-session recording. Starting it attaches Clipline's existing
full-session writer to the live encoded stream—or wakes capture when games-only mode is waiting—so
it does not create a second encoder. Stopping finalizes the session while the rolling replay buffer
continues. The left rail exposes these independently: Record changes to red `Rec` only while a
full-session writer is active, while Buffer reports the replay service as Off, Waiting, or Ready.
Both paths retain the existing non-destructive storage-quota lock.

The settings persistence/validation, hotkey action routing, manual games-only bypass, recorder
commands, and UI shell are covered by focused Rust and UI-contract tests. JavaScript syntax checks,
the full workspace suite, warning-denied workspace Clippy, fresh-cache Clipline Clippy, and the
post-clean Clipline test suite are green. The rebuilt app was relaunched for manual verification.

---

## Checkpoint (2026-08-08): Adaptive clip size display

Plan: `docs/superpowers/plans/2026-08-08-adaptive-clip-size-display.md` (`361b4d8`).

Library cards and Review metadata now switch from MB to GB at 1 GB using the existing shared size
formatter. Values round to the nearest tenth, so a `1559.7 MB` clip displays as `1.5 GB`. Rename
and loaded-metadata refreshes use the same formatter, preventing the label from reverting.

The reported-case formatter test, JavaScript syntax checks, full workspace suite, and
warning-denied workspace Clippy pass are green.

---

## Checkpoint (2026-08-08): Cloud upload completion handoff

Plan: `docs/superpowers/plans/2026-08-08-cloud-upload-completion-handoff.md` (`f57eb87`).

Completed public and unlisted Cloud uploads now copy the server-issued canonical share URL to the
clipboard automatically. Private uploads continue to expose no share URL. Clipboard permission or
ownership failures are reported separately and never change a successful upload into a failure.

When `Delete local after upload` succeeds and the backend confirms the local file is gone, the UI
closes Review and switches the Library to Cloud before reloading it. Requested-but-failed cleanup
does not redirect or close the preserved local clip.

The focused UI contract, JavaScript syntax check, full workspace suite, and warning-denied workspace
Clippy pass are green.

---

## Checkpoint (2026-08-08): League game type filtering

Plan: `docs/superpowers/plans/2026-08-08-league-game-type-filter.md` (`2b4714e`).

New League recordings are enriched once per match with the queue reported by the local League
Client. Clipline derives the client lockfile from the already-detected game executable and makes a
short, authenticated loopback-only request; it needs no Riot login, developer key, remote service,
or game-process access. Queue failures are best-effort and never stop recording.

The raw queue ID, a stable category, and a friendly label are merged into the existing
`clipline-session.json` sidecar. Late results update both replay match folders and full-session
folders created before League's APIs were ready. Existing sidecars remain backward-compatible.

The local Library shows the friendly mode on League cards and reveals a Game type selector when
categorized League recordings exist. Ranked Solo/Duo, Ranked Flex, Normal, ARAM, Arena, Custom,
Other, and legacy Unknown compose with the existing clip-kind filter and search/sort/group controls.

Focused LCU, sidecar, library, and UI-contract tests pass. The full workspace suite and a fresh-cache,
warning-denied workspace Clippy pass are also green.

---

## Checkpoint (2026-08-07): Nightly 0.1.46

Plan: `docs/superpowers/plans/2026-08-07-nightly-0.1.46.md` (`dfac393`).

Nightly 0.1.46 is the one-week soak candidate for Clipline's first stable release. It combines the
slim regular installer and on-demand FFmpeg runtime, lower tray memory through a destroyable
WebView, the sparse-capture GOP watchdog fix, first-run manual and one-click setup, F6 as the new
install default, cancellable and Library-accessible clipboard workflows, visible Cloud upload
progress, and the non-destructive saved-media quota lock.

PR #142 merged to `develop` at `7315a6e9` after green Ubuntu and Windows checks. Microsoft's
current WebView2 release documentation lists Runtime 151 as the stable line and SDK 1.0.4129.50 as
requiring Runtime 151.0.4129.50 or newer. The pinned standalone payload remains the later
151.0.4129.59 x64 Fixed Version CAB and was re-reviewed for this release on 2026-08-07.

The release commit advances only Clipline/Tauri version metadata, the WebView2 review dates, this
handoff, and the release plan from the CI-green merge. Publication and downloaded-asset hashes are
recorded here after all signed assets are independently verified.

**Published** on the rolling `nightly` prerelease from `develop` commit `9961ebe`. The `nightly`
tag and release both resolve to full commit `9961ebe19eac9044e120ce66b0a1d2bc0abbdc6e`. All seven
public assets were downloaded again and matched both the staged SHA-256 digest and GitHub's
reported digest.

| asset | bytes | sha256 |
| --- | ---: | --- |
| `Clipline_0.1.46_x64-setup.exe` | 9,825,253 | `1f95ffd8219d79cdc086c37711cd8b33f250a1aedc47641327c37ff9bc86024f` |
| `Clipline_0.1.46_x64-setup.exe.sig` | 420 | `08407689729aba00cad2e01aa5f3c4ee37f0062eb93aa6cf1db16bf25e9f8014` |
| `Clipline_0.1.46_x64-standalone-setup.exe` | 282,740,821 | `01c896d306b2adde338cf898ac7142a934d910947ec4548696e67443f8b924e8` |
| `Clipline_0.1.46_x64-standalone-setup.exe.sig` | 436 | `048b26fa2b7e87ee4a4062313352fc2e763d35395829c3a35ecb4ad9eb6c44da` |
| `latest.json` | 1,470 | `bc08c755f6ceb05f2f064e5e6b8053de70ba1c6d46b0cdf3752ca475bfe9c5bd` |
| `latest-standalone.json` | 1,497 | `af45c6cd9d17349c5431ba14601c8a50a3376ad05efc4327b6088c3649547d5a` |
| `release-notes-0.1.46.md` | 2,914 | `776b66a98428c55e175221c6b86c9e37dfa00f4b76660f7edfe0bd530cbb6e0c` |

Both downloaded manifests parse as version 0.1.46, point at their expected rolling release URLs,
and contain the exact downloaded sidecar signatures. Both downloaded installers verify under the
updater public key compiled into Clipline; both crossed installer/signature pairs are rejected.
The regular installer passes the ≤25 MiB slim-core gate with no `avcodec` marker, while archive
inspection confirms that the standalone contains its pinned FFmpeg and WebView2 payloads.

---

## Checkpoint (2026-08-07): saved-media quotas are non-destructive

Plan: `docs/superpowers/plans/2026-08-07-non-destructive-storage-quota.md` (`88e6d10`).

The oldest-first saved-clip collector has been removed from `clipline-storage`; there is no longer
an automatic saved-media deletion API. Storage scans are observational, and only explicit Library
deletes may remove a saved clip. Zero-byte reservations and temporary replay-cache segments remain
the only automatic cleanup targets. Short and imperfectly finalized non-empty full sessions are
kept for recovery instead of discarded.

The recorder now resolves and recovers its media root before opening capture hardware, then blocks
startup when the library has no capacity. Replay saves measure the selected encoded window and add
conservative muxing headroom before creating an output file. Full sessions reserve 64 MiB for safe
finalization; their once-per-second check combines the startup inventory total with only the active
file size instead of rescanning the media tree. Inspection failures are logged and skipped rather
than terminating recording. A completed output that unexpectedly crosses the limit is kept and
locks future recording.

Quota-full is a durable backend state that gates recorder starts, restarts, save commands, global
and low-level hotkeys, and tray saves. The frontend shows an accessible modal, marks recording as
disabled, and offers Library management, the media folder, Storage settings, and an explicit
recheck. Raising/disabling the quota, switching to a media folder with enough room, or deleting
enough clips clears the lock and resumes recording when it was previously desired.
Refresh-driven rechecks update the displayed usage silently, so dismissing the dialog to manage
clips does not reopen it after every deletion; the explicit Check again action may announce it.

The prior handoff entries describing saved-clip auto-GC are historical and are superseded by this
checkpoint and `ddoc.md`.

Validation is green: the full workspace test suite, fresh-cache warning-denied workspace Clippy,
JavaScript syntax checks, and diff checks all pass.

---

## Checkpoint (2026-08-07): cancellable clipboard export and library feedback

Plan: `docs/superpowers/plans/2026-08-07-clipboard-library-qol.md` (`02758a4`).

Clipboard share exports now have a process-owned generation token. Starting another copy cancels
the prior job; closing the main WebView to the tray or quitting Clipline also cancels the active
job. The FFmpeg polling loop observes cancellation every 25 ms, kills and reaps the child, and
returns through the existing temporary-file cleanup. Cancellation is rechecked before Windows
clipboard ownership changes, so a completed-but-abandoned export cannot replace clipboard data.

The Review copy button remains shareable by default through five minutes. Longer clips now copy
the original media file immediately, and Shift-click still explicitly copies the original. Local
Library cards expose both `Copy to clipboard` (original) and `Copy shareable clip` (forced
compatible export) in their right-click menu; cloud-only and game-play menus hide both actions.
Library share exports use the clip's default audio-track selection when the clip is not already
open in Review.

Cloud uploads now publish app-wide start and completion notices. While a local clip's cloud record
is queued, uploading, processing, or retrying, a spinner appears immediately after its Library title;
the existing byte progress, deck status, refresh arbitration, retry state, and local-delete
feedback remain intact.

The cancellation generation, five-minute rule, context-menu ownership, upload notices, and busy
indicator are contract-tested. Full workspace tests, fresh-cache warning-denied workspace Clippy,
JavaScript syntax checks, and diff checks are green. Manual retest: right-click a local clip and
try both copy actions; open a clip over five minutes and confirm normal toolbar Copy reports the
original; force a shareable export and close Clipline while it runs; upload a clip and confirm the
start notice, title spinner, and completion notice.

---

## Checkpoint (2026-08-07): one-click recommended setup

Plan: `docs/superpowers/plans/2026-08-07-smart-configuration.md` (`abbfbba8`).

The wizard now opens on a full-app welcome screen that introduces Clipline before showing two
prominent choices. `Start setup` opens the existing four-page manual wizard; `Set this up for me`
runs the recommended flow for users who do not want to tune it. The recommendation reuses the
existing wizard form and Settings transaction: device enumeration completes first, then the draft
is set to F6, 10 GB, launch on startup, primary display, default output audio at 100%,
30-second memory replay, 720p, Balanced quality, 60 FPS, pause without a game, and all built-in
game integrations. The default microphone is enabled at 100% mono only when an input device is
available.

F6 is also the backend settings default, startup-registration fallback, and initial rail label.
Existing saved hotkeys are preserved; this change intentionally does not migrate current users.

The same installed-game detector runs immediately and stages every result for addition. The flow
then jumps to Review, where a compact `Set up for you` card summarizes the profile, microphone
state, and detected-game count. Detection failure is non-fatal: Review explains it and Back exposes
the existing retry control. Back also lets the user edit the generated draft and detected-game
selection. Nothing is persisted until `Start Clipline`; finishing adds any staged games and uses
the existing `save_settings` transaction.

PR review hardening made the Settings replay path safe for existing users. Replayed setup seeds
every wizard-owned field from the saved settings, preserves the secondary hotkey, game auto-detect,
advanced recording mode, and other controls the wizard does not expose, and offers Cancel plus
Escape to discard the draft and return to Settings. Detected games remain staged through Review
and are added only inside the successful save attempt; scans lock navigation while pending and
their transient results reset whenever the wizard opens. Finishing a replay preserves the current
recording state, while a genuine first run still starts recording after save. Review now discloses
memory versus disk replay storage, the recommended preset selects the enumerated primary display,
and the automatic update check waits until genuine first-run setup closes.

The one-click markup, preset values, microphone availability rule, all-game selection, Review
state, welcome choice, and no-early-save boundary are protected by the UI contract. JavaScript
syntax, full workspace tests, warning-denied workspace Clippy from a clean `clipline-app` cache,
and diff checks are green. Manual retest: open Settings > Misc > Play first-time wizard, confirm
Cancel and Escape return to Misc without changing settings, then reopen it and verify `Start setup`
shows the saved values. Click `Set this up for me`, confirm the scan lands on Review with 720p /
60 FPS / Balanced / 30 sec in memory, and save only if those preset changes are wanted.

---

## Checkpoint (2026-08-06): first-run setup wizard

Plan: `docs/superpowers/plans/2026-08-06-first-run-setup-wizard.md` (`b681e28`).

Clipline now distinguishes a genuinely new install (neither `settings.json` nor its recovery copy
exists) from a recovered or damaged existing install. New installs keep the recorder stopped and
open a four-page, non-skippable setup flow inside the native shell. Existing installs retain their
previous startup behavior, and any successful settings save clears the in-process first-run flag so
a recreated WebView cannot reopen onboarding.

The wizard implements the approved Basics, Capture + recording, Games, and Review screens. Its
intentional first-run defaults are F6, the normal media directory, 10 GB, launch on startup,
output audio on/default/100%, microphone off/default/100%/mono, primary display, pause without a
game, 30-second replay, 1080p, Balanced quality, and 60 FPS. Supported game profiles come from the
real plugin catalog and start enabled according to their profile defaults. Other Games runs the
existing installed-game detector inline and converts selected results through the same custom-game
normalization used by Settings. Device enumeration, display enumeration, mic testing, folder
selection, hotkey parsing, and range presets are also shared with the existing UI.

Finishing copies the wizard choices into the existing Settings model, calls the existing
`save_settings` transaction, and only then starts recording. Save failures remain visible without
dismissing the wizard. First-run background controls are inert, the titlebar remains available, and
keyboard Tab can leave the hotkey recorder.

Settings now includes a `Misc` tab with a `Play first-time wizard` action. It reopens the real
wizard, protects unsaved Settings edits with the existing discard warning, seeds wizard controls
from saved settings, and resets transient state so the setup flow can be completed more than once
in the same app session. Detected Other Games support Select all, and checked games stay staged
until the final save; the redundant `Add selected games` step was removed.

Persistence/startup classification and UI contracts cover the new behavior. Full workspace tests,
fresh-cache warning-denied workspace Clippy, JavaScript syntax checks, formatting, and diff checks
are green. A development build launched against isolated `%APPDATA%`; Basics, device-backed Capture
+ recording, supported Games, and a real installed-game scan were visually checked at the normal
1200×760 inner window size. Manual retest: walk all four pages, optionally test the microphone and
game detector, finish setup, confirm recording starts, then restart and confirm the wizard does not
return.

---

## Checkpoint (2026-08-05): sparse-capture GOP watchdog

Plan: `docs/superpowers/plans/2026-08-05-sparse-capture-gop-watchdog.md` (`0d5ec35`).

A live Automatic/AMD AMF H.264 session stopped with `encoder did not produce a keyframe before
pending GOP duration exceeded 10.0 seconds`. The encoder was healthy: WGC can deliver no frames
while the captured display is static, but the recorder's missing-keyframe watchdog measured the
capture PTS span. AMD's GOP setting counts encoded frames, and its variable-rate MFT samples can
legitimately span the preceding static interval, so sparse input looked like a stalled encoder.

`Recorder` now measures unsealed GOP progress using encoded frame count and the first sample's
configured nominal duration. Later variable-rate sample durations and wall-clock PTS gaps no
longer advance the failure clock. The combined video/audio 64 MiB byte guard remains unchanged,
and a continuously emitting encoder that stops producing keyframes still fails after ten seconds
of encoded frame time.

The exact sparse-timestamp red/green regression, all 46 pipeline tests, full workspace tests,
fresh-cache capture Clippy, and warning-denied workspace Clippy are green. Manual retest: start
recording, leave the captured display static for at least 15 seconds, resume activity, and confirm
the recorder remains active and can save a replay.

---

## Checkpoint (2026-08-04): Slim-core destroyable WebView + on-demand FFmpeg

Plan: `docs/superpowers/plans/2026-08-04-slim-core-webview-ffmpeg.md`.

### What shipped in-tree
- **Milestone A:** `"create": false` cold autostart; async tray/close `Destroying`→`Destroyed` with queued open; per-window frontend readiness generations + durable status/warning replay.
- **Milestone B:** capability matrix; managed-runtime verifier separate from `locate()`; single-flight ensure/cancel/status with `archive_size`; replaceable FFmpeg encoder cache; **regular** `tauri.conf.json` no longer embeds `ffmpeg/` (standalone still may).

### Budgets / measurements
- Idle hard: **zero** Clipline WebView2 children; tree **PWS ≤120 MiB** (≤90 stretch). Harness CSV: destroy/autostart **70.9–92 MiB** PWS; recorder-stopped control **~14–15 MiB** PWS.
- Same-process destroy rebound ≤ first destroy +15 MiB (cycle + final). Absolute commit / cross-process cold deltas = telemetry only.
- Regular installer measured **9.35 MiB** (`9,808,604 bytes`) `Clipline_0.1.45_x64-setup.exe` after dropping `ffmpeg/` — under ≤**25 MB** hard gate; no `avcodec-*.dll` / no `avcodec` substring in setup. (Measure build used `createUpdaterArtifacts: false` locally; signed release build should stay in the same ballpark.)

### Core vs Optional
- **Core:** WGC/WASAPI, Hybrid MP4, MFT H.264, LoL markers, library/trim, Cloud, tray/hotkeys, on-demand FFmpeg *installer* UX.
- **Optional / separate:** managed FFmpeg bytes, standalone Fixed Version WebView2, osu! enrichment, disk replay (opt-in), native HEVC/AV1 preview, FFmpeg-free share export (deferred).

### Operator notes
- Tray/close destroys the UI; Open recreates and rehydrates via `frontend_ready`.
- `ensure_ffmpeg_runtime` is no-op only for `ManagedVerified` LOCALAPPDATA trees; PATH/override = `ExternalUnmanaged`.
- Do **not** default disk replay on; Cloud stays Core.

### PR #139 review fixes (2026-08-05)
- Managed FFmpeg install/status/cancel is reachable from Settings and from blocked poster, audio-preview, and shareable Copy Clip actions; successful installs refresh encoder capabilities and retry the blocked action.
- Cancellation remains worker-owned through extraction and crosses a locked, non-cancellable publish boundary; failed/cancelled workers clean staging before publishing terminal state.
- Runtime hashing streams in 64 KiB chunks, extraction hashes while copying, status verification runs off the async/UI thread, and successful publication reuses staged verification instead of rereading the full runtime tree.
- A failed WebView destroy restores the live frontend readiness generation and lifecycle mode instead of leaving the shell stuck in `Destroying`.
- The standalone/offline Tauri overlay retains the FFmpeg verification preflight even though the regular slim config no longer runs or bundles it.

---

## Checkpoint (2026-08-04): Nightly 0.1.45

Plan: `docs/superpowers/plans/2026-08-04-nightly-0.1.45.md` (`59a358b`).

Nightly 0.1.45 publishes **#138**, the review-playback first-frame flicker fix. New finalized
recordings no longer preserve positive internal video gaps shorter than the preceding frame as
empty MP4 edits. Instead, the shared writer extends that preceding frame through the unpresentable
rounding gap while retaining leading gaps, frame-sized or larger gaps, all audio gaps, and backward
timestamp rejection. Trims and selected-audio remuxes use the same normalized writer path.

PR #138 merged to `develop` as `673cde5` after green Ubuntu, Windows, and Greptile checks and a
non-blocking review. Microsoft's live Fixed Version selector now offers 151.0.4129.59 for x64, so
the standalone runtime advances from 150.0.4078.83 for this release. The official x64 CAB is
304,114,944 bytes with SHA-256
`056858a027a7bf29893b6013c0eb0c6ea7e29755a20c9d043be469d9d78657dc`.

Both release-input preflights, full workspace tests, fresh-cache warning-denied workspace Clippy,
release-version metadata validation, and the release-only diff check are green.

**Published** on the rolling `nightly` prerelease from `develop` commit `1493535`, seven assets.
The `nightly` tag and release both resolve to full commit
`14935359c9e865db4e6ad7a406c8119b4a235ff7`. Every public asset was downloaded again and matched
the staged SHA-256 digest and GitHub's reported digest.

| asset | bytes | sha256 |
| --- | ---: | --- |
| `Clipline_0.1.45_x64-setup.exe` | 54,318,090 | `6a56ef81be050e486d1cee60ce6dc66ad3a656c8e62dce13852aa116aec04a4c` |
| `Clipline_0.1.45_x64-setup.exe.sig` | 420 | `c5a72cbe2e20b6d38c7c4ed7cde8132a35c50032fb856397622ea968051a2117` |
| `Clipline_0.1.45_x64-standalone-setup.exe` | 282,607,582 | `0a102ec9cf135dc65fd513b2aafd630fc69a3127ac7e2bfb90651c697803c893` |
| `Clipline_0.1.45_x64-standalone-setup.exe.sig` | 436 | `02868fe3b820a6121876ad285d32bb31b38e45cc6df7ceae4d5556416338b589` |
| `latest.json` | 1,407 | `6df7c9c5a4d10dc7b06c0157eb2b27a8de41ed2913602ba1d496a9ae7652f64a` |
| `latest-standalone.json` | 1,433 | `04e104c2e29d4e8ef8f362d74628c2c6bbb00271092cf88ad8be046661efa8d1` |
| `release-notes-0.1.45.md` | 2,446 | `783c31eca2c48c99bb2146c69e00229c8c6967af75869431a0638727c600160e` |

Both downloaded manifests parse as version 0.1.45, point at their expected rolling release URLs,
and contain the exact downloaded sidecar signatures. Both public installers verify under the
updater public key compiled into Clipline; both crossed installer/signature pairs are correctly
rejected.

The standalone installer was extracted without installation and launched against isolated app
data. Its packaged 0.1.45 app and all seven WebView2 children used the bundled, Authenticode-valid
Microsoft 151.0.4129.59 runtime. The reporter's 29.007-second H.264 clip loaded with both audio
tracks selected and played through `ended` with monotonic media time and no media, page, console,
or app-log error. Runtime probing enabled H.264 and correctly left unavailable HEVC and AV1
disabled on this machine.

GitHub CI does not run on the release-only push to `develop`. The release commit's application
source is identical to CI-green merge `673cde5`; its delta is limited to version metadata, WebView2
runtime metadata/configuration, and release documentation.

## Checkpoint (2026-08-04): review video edit-list flicker

Plan: `docs/superpowers/plans/2026-08-04-review-video-edit-list-flicker.md` (`77fa3de`).

An affected 29.007-second user clip flashes its stale initial frame twice during playback in
Clipline but not in a desktop player. Its H.264 stream has 1,740 unique, strictly ordered decoded
frames and no decode errors, so the apparent first-frame repeats are not present in the source
picture data. The video track instead has three internal empty edits, each exactly one 90 kHz tick
(11 microseconds), at approximately 5.003, 14.506, and 27.006 seconds. Capture-clock rounding can
put a fragment one tick beyond the MP4 writer frontier; desktop players conceal these unpresentable
gaps, while WebView2 can briefly expose its stale initial video surface at an edit boundary.

`HybridMp4Writer::set_track_decode_time` now absorbs only positive internal video gaps shorter than
the preceding sample by extending that sample's duration. It updates the duration run, media
duration, presentation run, and next decode time together. Leading video gaps, frame-sized or larger
video gaps, every audio gap, and backward-time rejection are unchanged. Because trimming and audio
track selection use the same writer, remuxes of older affected clips are normalized as well as new
recordings.

The supplied clip remuxes without a video edit list while retaining all 1,740 video frames and both
1,450-packet Opus tracks. Decoded video has the same aggregate MD5 before and after, total container
duration is unchanged, and video duration grows by only the three absorbed ticks (33 microseconds).
The focused red/green regression, complete `clipline-mp4` suite, full workspace tests, targeted
formatting, diff check, and fresh-cache warning-denied workspace Clippy are green. A fresh
development build was launched successfully; the user-visible WebView playback check remains.

Manual retest: play a new 30-second output-plus-microphone clip end to end, repeat with only Output
Audio selected, then seek and replay while checking for flashes and A/V drift. A deliberate capture
interruption lasting at least one video frame should still remain an explicit timeline gap.

## Checkpoint (2026-08-02): Nightly 0.1.44

Plan: `docs/superpowers/plans/2026-08-02-nightly-0.1.44.md`.

Nightly 0.1.44 publishes **#133**, the support-report-driven multitrack audio mixing and diagnostic
redaction reliability release.

User-visible since 0.1.43: cloud uploads and normal Copy exports can combine output and microphone
tracks whose starts are offset by less than one Opus packet without producing overlapping or
backward MP4 timestamps. Mixing now uses one continuous 48 kHz timeline, consumes each track's own
pre-skip, preserves long gaps without manufacturing silence packets, and rejects corrupt MP4 versus
decoded Opus duration mismatches beyond the supported one-tick quantization tolerance. Support
reports also preserve valid JSONL after redacting JSON-escaped Windows paths.

PR #133 is merged to `develop` as `d149b50` with green Ubuntu, Windows, and Greptile checks; both
Codex review threads were answered and resolved before merge. Microsoft's current official Fixed
Version download remains 150.0.4078.83, matching the staged standalone runtime, and its required
review date was refreshed for this release.

**Published** on the rolling `nightly` prerelease from `develop` commit `bd76a6e`, seven assets.
Every asset was downloaded again from the GitHub release and matched the staged SHA-256 digest.
Both downloaded manifests parse as version 0.1.44, point at their expected rolling release URLs,
and contain the exact downloaded sidecar signatures. Both downloaded installers verify under the
updater public key compiled into Clipline; crossing the standalone signature onto the regular
installer is correctly rejected.

| asset | bytes | sha256 |
| --- | --- | --- |
| `Clipline_0.1.44_x64-setup.exe` | 54,320,782 | `820df11c22acfbe93423685281d364d72c0e96e61b0affec5613ad79ea09c8fe` |
| `Clipline_0.1.44_x64-standalone-setup.exe` | 277,012,373 | `4700e21da8b1f65b5d05501b7751e74d7bc4d13089f60a11a9c897c3969e17ca` |

GitHub CI does not run on version-only pushes to `develop`; the release commit's application source
is identical to CI-green merge `d149b50`. Its delta is limited to three version strings, WebView2
review dates, and release documentation. Full workspace tests, a clean-cache warning-denied
workspace Clippy run, both release-input preflights, manifest validation, and local updater
signature verification passed before publication.

The standalone installer was extracted without installation and launched against isolated app data.
Its packaged 0.1.44 app and all six WebView2 children used the bundled 150.0.4078.83 runtime. It
loaded a ten-second H.264 clip with separate output and microphone Opus tracks, prepared both audio
previews, showed `2/2 selected`, and played through `ended` with no media, page, or global error.
Runtime probing reported H.264 and AV1 support, correctly left HEVC unavailable on this machine, and
found three encoders.

## Checkpoint (2026-08-02): valid redacted support JSON

Plan: `docs/superpowers/plans/2026-08-02-support-log-json-redaction.md` (`4adecf7`).

Support report log entries remain valid JSONL when diagnostic strings contain Windows drive paths.
The shared path regex previously consumed only the first backslash of JSON's doubled `\\` path
separator, leaving an invalid escape such as `\U` in the redacted line. Path separators now consume
one or more adjacent backslashes, covering both plain diagnostic text and JSON-escaped strings while
preserving the existing redaction and bundle structure. The fix and exact parse-after-redaction
regression are commit `e386e64`.

The focused red/green regression, complete application suite, full workspace suite, fresh-cache app
Clippy, warning-denied workspace Clippy, formatting, and diff checks are green.

## Checkpoint (2026-08-02): staggered selected-audio mixing

Plan: `docs/superpowers/plans/2026-08-02-staggered-audio-mix.md` (`7e71a86`).

A 0.1.43 support report reproduced `unsupported mp4: overlapping or backward sample presentation
times` when both output and microphone audio were selected for a cloud upload or shareable Copy.
The native Opus mixer emitted one full packet at every source packet start, so two valid tracks
offset by less than one packet produced overlapping mixed samples that the final remux correctly
rejected.

The shared file-backed and in-memory mixer now maps every selected track onto one continuous
48 kHz timeline and emits fixed, non-overlapping 20 ms packets. It handles sub-packet track offsets,
consumes each source track's own Opus pre-skip, tolerates normal 959/961-tick container-duration
quantization, preserves long gaps without encoding thousands of silent packets, and bounds decoded
packet expansion before allocation. The fix is commit `5037755`.

PR #133 review follow-up (`docs/superpowers/plans/2026-08-02-pr133-review-followup.md`,
`fee4e01`) additionally rejects MP4 sample-table and decoded Opus duration mismatches beyond the
supported ±1-tick quantization before PCM can be cropped or padded (`a11cf49`). Codex's separate
commit-history comment required no rewrite: both original plan commits already precede their
respective implementation commits and each fix retains its own rollback boundary.

The exact staggered-track file regression, the complete `clipline-mp4` suite, full workspace tests,
fresh-cache crate Clippy, and warning-denied workspace Clippy are green. The report's separately
observed malformed redacted-log JSON is fixed by the checkpoint above.

## Checkpoint (2026-07-29): Nightly 0.1.43

Plan: `docs/superpowers/plans/2026-07-29-nightly-0.1.43.md`.

Nightly 0.1.43 publishes the merged sharing and cloud-upload reliability work: **#130** (shareable
H.264/AAC clipboard exports), **#131** (stable review state and feedback after cloud uploads), and
**#105** (canonical public Cloud share URLs).

User-visible since 0.1.42: normal Copy now produces a broadly compatible H.264/AAC-LC MP4 while
preserving the selected audio, and Shift+click copies the untouched original; HEVC/AV1 sources use a
proven H.264 encoder fallback. Cloud upload completion keeps the current review open across
equivalent Windows path spellings, confirms intentional local deletion after foreground refresh,
and retains cleanup errors. Public and unlisted Cloud clips copy the API-provided canonical public
URL so chat clients can unfurl title, poster, and video metadata; private clips expose no share-link
action.

All three PRs are merged to `develop` with green Ubuntu, Windows, and Greptile checks. Microsoft's
current official stable WebView2 release remains 150.0.4078.83, matching the staged standalone
runtime; its required review date was refreshed for this release.

**Published** on the rolling `nightly` prerelease from `develop` commit `7af00d5`, seven assets.
Both installers were downloaded again through their public release URLs, matched against the staged
bytes, and verified using the signature in the corresponding downloaded manifest under the updater
public key compiled into Clipline:

| asset | bytes | sha256 |
| --- | --- | --- |
| `Clipline_0.1.43_x64-setup.exe` | 54,315,070 | `b4e4cb2aa8a8b3ff98be5de511299b04045c42b9d4a11c8ccfde00354b8bbd4d` |
| `Clipline_0.1.43_x64-standalone-setup.exe` | 276,912,747 | `4efdfa6cbbc23fe2d9c806e833df82286047fa150209e6bed4d2550c5576393a` |

GitHub CI did not run on release commit `7af00d5` because the workflow triggers on pull requests and
pushes to `main`, not version-bump pushes to `develop`; GitHub reports zero check runs for that SHA.
The release commit's application source is identical to CI-green merge `29b5109`. Its delta is
limited to three version strings, the WebView2 review date, and two release documents. Full
workspace tests, fresh-cache warning-denied Clippy, and both release-input preflights passed
locally before packaging. The published standalone installer was then extracted into an isolated
directory without installation: its packaged app launched seven processes from the bundled
150.0.4078.83 runtime, played a 10-second H.264 clip plus both output and microphone Opus sidecars
through `ended` with no media/page error, and reported H.264, HEVC, and AV1 decodable.

## Checkpoint (2026-07-29): PR #131 Codex review follow-up

Plan: `docs/superpowers/plans/2026-07-29-pr131-codex-review-followups.md`.

Two actionable Codex findings are fixed. When an authoritative Library refresh pairs equivalent
Windows paths such as `\\?\D:\…` and `D:\…`, the refreshed clip metadata is now merged while the
active review keeps its original path spelling. This prevents the video source and later
path-keyed actions from being silently rewritten during alias reconciliation.

Cloud-upload feedback also respects background refresh deferral. If an upload finishes while the
Library is not foreground-current, its cleanup error and `Delete local after upload` confirmation
are retained in one bounded pending slot. The next completed foreground refresh first reconciles
the viewer, then publishes the deferred feedback exactly once. The other Codex comments required
no new change: plan and implementation were already separate commits, and cleanup-error ordering
was fixed in the preceding Greptile follow-up.

Focused red/green UI contracts, `cargo test --workspace`, and a fresh-cache
`cargo clippy --workspace --all-targets -- -D warnings` are green.

## Checkpoint (2026-07-29): PR #131 review follow-up

Plan: `docs/superpowers/plans/2026-07-29-pr131-review-followup.md`.

Greptile's P1 review finding was valid: `uploadClipToCloud` published the backend cleanup error
before the authoritative Library refresh, whose partial-scan warning handler owns the same global
error surface and could overwrite the more actionable cleanup failure. Cleanup errors are now
republished after `await refresh()`, while uploads without a backend error continue to leave any
Library scan warning visible.

The UI contract regression requires that ordering. Its red/green run, `cargo test --workspace`, and
a fresh-cache `cargo clippy --workspace --all-targets -- -D warnings` pass are green.

## Checkpoint (2026-07-28): cloud upload review completion

Plan: `docs/superpowers/plans/2026-07-28-cloud-upload-review-completion.md`.

Cloud upload completion no longer ejects freshly exported trims from review merely because Windows
spells the canonical export path as `\\?\D:\…` and the authoritative Library rescan spells the same
path as `D:\…`. Active-clip reconciliation now uses the existing Windows-aware path identity helper
instead of raw string equality, so uploads that preserve the local MP4 keep the viewer open.

`CloudUploadResult` now explicitly reports `local_deleted`. When `Delete local after upload`
successfully removes the primary MP4, the authoritative refresh intentionally returns to the
Library and the global notice surface confirms `cloud upload ready · local copy deleted`. If cloud
media verification or primary deletion fails, the local review remains open; backend post-upload
or cleanup errors are surfaced globally instead of being hidden behind a generic ready status.
Primary deletion is still reported accurately if a later sidecar cleanup fails.

Focused red/green regressions cover path-equivalent refresh behavior, the post-delete notice
contract, cleanup-error visibility, and upload-result serialization. `cargo test --workspace` is
green and a fresh-cache `cargo clippy --workspace --all-targets -- -D warnings` pass is clean.

## Checkpoint (2026-07-28): shareable clipboard PR review follow-ups

Plan: `docs/superpowers/plans/2026-07-28-pr130-review-followups.md`.

PR #130 review feedback is implemented. HEVC/AV1 share exports now reuse the capture pipeline's
proven per-backend H.264 rate-control flags at an 8 Mbps target and 16 Mbps buffer, instead of
relying on encoder defaults. The entire ordered encoder fallback sequence shares one
duration-scaled deadline, so each failed backend cannot restart the full timeout. Cache pruning now
recognizes both legacy `.mp4.tmp` files and the unique, potentially nested
`.mp4.<pid>.<counter>.tmp` intermediates left by abandoned exports while retaining malformed or
unowned lookalikes.

The cache namespace is `share-export-v3-aac-h264-cbr8m`, invalidating prior HEVC/AV1 transcodes made
with default encoder settings. Focused regressions, the CI-mode full workspace suite, and
warning-denied workspace Clippy pass. The unrelated interactive-desktop WGC device test timed out
waiting for its first frame in both the initial non-CI workspace run and an isolated retry; it is
self-skipped under the repository's documented CI condition and no WGC code changed in this work.

## Checkpoint (2026-07-27): shareable clipboard export

Plan: `docs/superpowers/plans/2026-07-27-shareable-clipboard-export.md`.

The review Copy button now prepares a broadly shareable MP4 by default. It preserves the current
audio selection, natively remuxes one selected Opus track or mixes multiple selected tracks, then
uses the separately spawned bundled LGPL FFmpeg process to encode one 48 kHz stereo AAC-LC track.
H.264 video is stream-copied without quality loss. Explicit HEVC/AV1 recordings are detected from
their MP4 sample entries and tried through the machine's proven FFmpeg H.264 encoders instead of
silently producing another incompatible file. Shift+click copies the untouched source MP4 with all
original codecs and tracks.

The cache namespace is `share-export-v3-aac-h264-cbr8m`, so earlier Opus-in-MP4 clipboard exports
cannot be reused. FFmpeg work runs off the UI thread, drains bounded diagnostics, has a
duration-scaled hard timeout, cleans intermediate/partial files, and publishes the cache entry
atomically. The button tooltip documents Shift+click, and progress/success text distinguishes
shareable and original copies.

The pinned release FFmpeg runtime was staged and a real cached H.264/Opus clip was converted to
H.264 plus one `mp4a` AAC-LC 48 kHz stereo track. Focused MP4/library/UI tests pass, the full
workspace suite passes, and warning-denied workspace Clippy is clean. The first workspace run was
concurrent with Clippy and triggered the existing real-device WGC timing assertion under load; the
device test passed immediately in isolation and the sequential full workspace rerun passed.

## Checkpoint (2026-07-26): Nightly 0.1.42

Plan: `docs/superpowers/plans/2026-07-26-nightly-0.1.42.md`.

Nightly 0.1.42 publishes the merged memory-footprint and review-audio work: **#109** (clip-start audio
repeat), **#106** (replay retention, hidden-webview memory, split meter), and **#107** (memory
follow-ups, native software H.264 MFT, FFmpeg thumbnail hardening).

User-visible since 0.1.41: the split-second audio repeat at the start of every clip is gone; replay
memory tracks the footage a save can use rather than the byte budget's 2× overshoot headroom (85.8 MB
→ ~45 MB retained at the dev machine's settings, recording process 147–180 MB → ~103 MB); hiding to
the tray releases WebView2 rendering resources instead of keeping them resident (tray-idle tree ~335 MB
→ ~155 MB) and a cold autostart no longer renders indefinitely; the RAM meter separates Clipline's own
process from child processes; and large-library rendering is bounded with self-recovering thumbnails,
taskbar lifecycle recovery without focus, and active clip sources protected during upload.

All three PRs were manually verified on hardware before release: warm-path clip open and scrub for the
audio fix, the rail meter and a five-minute tray hide with hotkey saves for the memory work, and a
full pass on the merged `develop` build.

**Not in this release:** the scrub and track-switch audio alignment work is specification only and
deliberately unimplemented — issue #110, branch `review-audio-alignment`. Those defects predate this
release and are unchanged by it. The brief echo when switching audio tracks mid-playback is a known,
accepted residual.

**Published** on the rolling `nightly` prerelease from `develop` commit `e97c750`, seven assets. Both
installers were verified after publication by downloading them from their public URLs and confirming
the signature in each manifest validates the downloaded bytes under the updater public key in
`tauri.conf.json` — the same check the updater performs:

| asset | bytes | sha256 |
| --- | --- | --- |
| `Clipline_0.1.42_x64-setup.exe` | 54,308,414 | `7a0e000d58bd90cd6c3651bcff7431d58ce5a66f596b2c4a52e3d13f574628fa` |
| `Clipline_0.1.42_x64-standalone-setup.exe` | 276,937,081 | `69476973aedad680c7f9b74623b90f13eeabe5864b8c24a97c746ae52438b258` |

GitHub CI did not run on `e97c750`: `ci.yml` triggers only on pushes to `main` and on pull requests,
so a version-bump push to `develop` produces zero checks. Gates were run locally instead — 1210
workspace tests, fresh-cache warning-denied Clippy, and both release-input preflights — and the
release commit's code is byte-identical to CI-green merge commit `ae34662`, the delta being three
version strings and two docs. `docs/release-updates.md` now records this and the other release traps.

## Checkpoint (2026-07-25): FFmpeg thumbnail reliability

Plan: `docs/superpowers/plans/2026-07-25-ffmpeg-thumbnail-reliability.md`.

Thumbnail failures on source builds and some installed machines had three indistinguishable causes:
the executable search omitted the installed `%LOCALAPPDATA%\Clipline\ffmpeg` runtime, release
bundling could silently consume the gitignored README-only staging directory, and the FFmpeg child
wrote its temporary JPEG beside the clip where Windows Controlled Folder Access can deny an
independently distributed process. The gallery swallowed every backend error into the same gradient
fallback, leaving users no recovery path.

FFmpeg discovery now checks the installed LocalAppData runtime before the legacy roaming development
bundle and PATH, deduplicating candidates while keeping the explicit and packaged overrides first.
Poster extraction emits one bounded MJPEG through concurrently drained stdout/stderr pipes; Clipline
itself owns and atomically publishes the sibling temporary file. Missing-runtime errors are logged
once by bounded category, without clip paths or FFmpeg stderr, and show a persistent Library warning
with an in-process `Retry thumbnails` action. Other per-media failures remain local gradient
fallbacks.

Every Tauri bundle now runs the offline `scripts/verify-ffmpeg-resource.ps1` preflight. It rejects
missing, unexpected, modified, reparse-point, provenance-mismatched, version-mismatched, GPL, or
nonfree payloads before packaging. The source payload remains intentionally gitignored and the
existing pinned staging workflow remains the only networked release step.

Validation is green:

- `cargo test --workspace`
- cold-cache `cargo clippy --workspace --all-targets -- -D warnings`
- JavaScript syntax, PowerShell parser, formatting, and `git diff --check`
- installed payload verification, with README-only staging rejected before bundling
- Computer Use E2E: a debug build regenerated a poster from the installed LocalAppData fallback;
  removing every runtime produced the warning, then restoring FFmpeg and clicking Retry regenerated
  the missing poster without an app restart

## Checkpoint (2026-07-25): PR #107 review follow-ups

Plan: `docs/superpowers/plans/2026-07-25-pr-107-review-follow-ups.md`.

The native lifecycle no longer gates `Foreground` publication on fallible show, restore, or focus
calls. Both focus and resize events now reconcile the authoritative minimized state, so taskbar
restores that omit a focus event re-show the WebView2 controller before publishing `Foreground`.

Large-library renders build one normalized local-path index, use constant-size gallery identity
inputs already collected during filtering/sorting, and expire negative poster entries after 30
seconds. FFmpeg discovery caches successes only. The bulk-selection label now says “Select page.”

Upload leases now track the underlying Windows file identity, including hard-link and junction
aliases. Delete/rename return an intentional “clip is uploading” error, and quota GC protects active
sources while continuing with the next deletable clip. Software MFT caller-owned output samples are
reused after clearing attributes and logical length, and activated MFTs call `ShutdownObject` on
normal drop and constructor-error unwind. Drain continues to pass the input stream ID, matching
Microsoft's corrected Media Foundation documentation.

The second review tightened test and measurement portability: child WebView2 processes that exit
mid-sample are skipped atomically while root-counter failures stay fatal, the poster timeout fixture
re-invokes the Rust test binary instead of depending on PowerShell/PATH, and one Boa regression now
cross-checks gallery path keys against player path equality. The active-upload identity lock remains
intentional: it linearizes kernel lease acquisition with registry publication, and measured local
contention was only tens of microseconds per candidate open.

Validation is green:

- `cargo test --workspace`
- fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`
- real 30-frame WARP software-MFT encode/reuse regression
- JavaScript syntax, PowerShell parser, formatting, and `git diff --check`
- Computer Use native minimize/restore smoke; the restored app rendered the full library instead of
  a blank WebView and was left open in `Waiting`

## Checkpoint (2026-07-25): native Microsoft software H.264 MFT

Plan: `docs/superpowers/plans/2026-07-25-native-software-mft-h264.md`.

The `MfSoftware` probe result is now an executable native path rather than an advertised-but-skipped
candidate. `SoftwareMftH264Encoder` selects only Microsoft's inbox synchronous H.264 MFT, converts
the captured GPU BGRA frame to CPU NV12, feeds aligned system-memory samples, and emits the same
AVCC packet/config contract as the existing async hardware MFT. It preserves the caller's
timestamps and durations, honors transforms that supply their own output samples or require caller
allocation, refreshes output-stream requirements after stream changes, and drains with the actual
input stream ID. The existing FFmpeg `h264_mf -hw_encoding 0` route remains the separate-process
fallback when available.

The Windows integration regression uses a WARP D3D device to encode 30 frames at 640x360 through
the advertised inbox transform, checks exact timestamp cardinality, AVCC framing, SPS/PPS, and the
first IDR. It skips when that optional Windows component is absent (notably some Windows Server CI
images); the dev machine exercises it for real. The service routing regressions prove MFT software
selection cannot silently fall through to FFmpeg.

Validation is green:

- `cargo test --workspace`
- fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`
- focused real WARP software-MFT encode and application routing tests
- Computer Use E2E: the app reported `Software · H.264`, recorded the 1280x800 display, saved and
  played a 29.4-second two-audio-track MP4, then stopped and finalized without an encoder error.
  The temporary games-only setting change was restored and the app was left armed in `Waiting`.

The E2E artifact is
`C:\Users\dain9\Videos\Clipline\2026-07-25 06-44\clip_1784987122.mp4` (1.7 MB). Its optional audio
preview sidecar reported that FFmpeg was unavailable, but native WebView2 playback of the main MP4
and its selectable audio tracks succeeded; sidecar extraction is separate from recording.

## Checkpoint (2026-07-25): Memory follow-up after PR #106

Plan: `docs/superpowers/plans/2026-07-24-memory-follow-up.md`.

This follow-up supersedes the retention and save-path implementation details in the earlier
memory-footprint checkpoint below.

**Save Replay no longer duplicates the encoded window.** A memory-backed save borrows the
`Segment` payloads already owned by the ring. A disk-backed save keeps payload-free segment
descriptors, validates the selected file region, opens one segment at a time, and streams samples
through the MP4 writer's 64 KiB transfer buffer. Audio-prefix selection is a metadata view rather
than a mutation/copy. RAM and disk paths have a byte-identical multitrack regression, including a
mid-window audio prefix.

**The ring now retains the exact usable replay span.** Duration pressure keeps the latest keyframe
at-or-before the requested cutoff across the existing ring plus the incoming segment; there is no
fixed 15 s retention margin. Byte pressure can still advance to the next keyframe, because the hard
memory cap wins during genuine encoder overshoot. The persisted `buffer_seconds` field remains only
as a normalized compatibility mirror of `replay_window_s`; runtime no longer treats it as a second
setting. The capture seed allocation is moved instead of cloned, sealed GOP payload/sample vectors
are exact-sized, and the application-owned WGC latest-frame queue is one frame (the required WinRT
frame-pool depth remains two).

**Hidden UI work is revisioned and bounded.** Native state records `Foreground`, `Tray`, or
`Taskbar` with a monotonic revision. `frontend_ready` returns a snapshot after the lifecycle
listener is installed, and revision-gap recovery forces teardown/refresh if an event was missed.
Once native hide/minimize succeeds, background entry invalidates local/cloud work, stops microphone
testing and Web Audio, releases review media, disconnects poster observation, removes both gallery
roots, hides the controller, and requests WebView2 `Low`. Foreground restore uses `Normal`, restores
the controller, and coalesces deferred work into one refresh. Async settings/device loads, cloud
media, rename restoration, posters, and boot work all reject stale lifecycle generations.

**Large libraries, posters, uploads, and session metadata have explicit bounds.**

- Local and cloud galleries render at most 60 cards per page. Off-page/inactive image sources and
  DOM are released; selection remains path-keyed across pages.
- Poster URL/unavailable entries use a 120-entry LRU. Cached and uncached posters share the same
  viewport gate. Frontend requests and backend FFmpeg extraction are each capped at two, backend
  extraction is single-flight per canonical clip, FFmpeg discovery is cached, and children have a
  30 s execution timeout followed by kill/reap, with 64 KiB bounded stderr.
- Multipart uploads reopen a bounded file slice for every attempt and stream it instead of
  allocating a server-sized part (previously up to 64 MiB). Two top-level uploads may run at once.
  A Windows sharing lease keeps the source immutable from validation/checksum through every
  direct/proxy retry.
- Full-session MP4 duration entries are aggregated online, all-sync tracks keep no `stss` vector,
  video stores only sync-sample numbers, chunk offsets use 8 bytes each, and `stsc` changes are
  run-length encoded as fragments arrive. Replay-only game markers prune against the recorder's
  actual oldest retained media timestamp, preserving keyframe lead-in and encoder lag.

Validation on the combined tree is green:

- `cargo test --workspace`
- fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo fmt --all -- --check`
- JavaScript syntax checks, PowerShell parser check, and `git diff --check`

`scripts/measure-save-replay-memory.ps1` now samples root/child private working set and private
commit every 50–100 ms during repeated real saves, with GPU local/non-local allocations recorded
separately. **No new before/after numbers are claimed yet**: the minimum/default/maximum and
RAM/disk matrix needs real capture footage and deliberate settings changes. Do not substitute the
older resident-set measurements below for that run.

Remaining conditional risk: ISO-BMFF requires one final sample-size entry per variable-sized
sample. `TrackState::sizes` and the serialized final `moov` therefore still grow with a multi-hour
full session and briefly coexist at finalize. Measure that metadata at the intended maximum session
length before adding a file-backed table spool or rebuilding tables from the already-written
fragment metadata; either is a larger crash-recovery change than the online table compression.

Manual acceptance checklist:

1. Let both RAM and disk replay modes fill, save repeatedly with output plus microphone/game audio,
   and verify playable files, duration coverage, audio sync, and no save-time memory spike near the
   ring size.
2. Exercise 5 s, default 60 s, and maximum 120 s replay settings; verify the compatibility field
   round-trips to the same value and saved coverage starts at the covering keyframe.
3. Hide to tray and taskbar while a poster/cloud request and microphone test are active, save by
   global hotkey, then reveal; verify the mic stays stopped, no blank window appears, and the
   gallery refreshes once without stale video reattaching.
4. Page through local/cloud libraries larger than 60 clips, including search/group/sort changes,
   cross-page selection, rename/delete, and account/media-root changes; verify counts, images, and
   poster cache invalidation.
5. Retry both direct and proxy multipart uploads and try to rename/delete the source while one is
   active; mutation should be rejected until the upload releases its lease.

## Checkpoint (2026-07-25): Memory footprint reduction

Plan: `docs/superpowers/plans/2026-07-24-memory-footprint-reduction.md`.

**Replay retention is now bounded by span as well as bytes.** `estimated_buffer_bytes` sizes the
ring with a 2× encoder-overshoot headroom so a bitrate spike cannot evict footage the save window
needs — but eviction was byte-only, so the headroom became a target instead of a cap: the ring grew
until it *reached* the budget, holding ~2× the usable footage, and ~5× when the encoder undershoots
on low-motion content (fewer bytes/second means more seconds fit under the cap). `planning::
eviction_plan` now resolves both bounds in one plan — larger count wins, then advanced to the next
keyframe so the front always starts a decodable GOP. Sequencing them separately would let the byte
bound, which has no keyframe awareness, strand a headless GOP. Retention is derived via
`replay_buffer_seconds`, never read from `AppSettings::buffer_seconds`: `save_to` normalizes only a
clone, and validation accepts `buffer_seconds == replay_window_s`, which would leave zero headroom.
Measured on the dev machine (30 s window, 720p Sharp): ring 85.8 MB cap → ~45 MB retained, app
process plateau 147–180 MB → ~103 MB, held across a 12-minute soak.

**WebView2 no longer stays fully resident in the tray.** `WebviewWindow::hide` hides only the
native window; the controller kept rendering with nothing on screen (hidden four minutes moved
child private working set by <1 MB, GPU pinned at 132.0 MB). Two changes: `Webview::hide/show`,
which reaches `SetIsVisible` through wry with no COM or new unsafe, and
`MemoryUsageTargetLevel::Low` on hide / `Normal` on reveal. Visibility alone reclaimed only ~20 MiB
and **missed the plan's 40 MiB gate** — kept anyway because not rendering an invisible window is
correct, and because `--autostart` skips `open_main_window` entirely and was rendering
indefinitely. `Low` cleared the gate by ~4.5×: 188.3 / 199.2 / 177.9 MiB, tray-idle tree resident
set ~335 MB → ~155 MB. `Low` keeps scripts and network alive, unlike `TrySuspend`; do not mix the
two models.

Three precision notes on that measurement, because the headline is easy to overstate:

- It is **trimmed from the resident set**, not proven released. Only private working set was
  sampled; the private-commit cross-check was not run, so decommit vs. page-out is unmeasured.
  `scripts/measure-hidden-webview-memory.ps1` records commit alongside it for a decisive re-run.
- 188.3 MiB is the **combined** visible→hidden effect of playback suspension, `SetIsVisible` and
  `Low`. Subtracting the visibility-only median puts `Low`'s increment near **168 MiB**.
- **Two confirmed runs plus one corroborating run.** Run 3's playback probe returned empty and its
  GPU ended at 33.8 MiB rather than ~5 MiB. The committed harness now fails closed on missing
  playback confirmation instead of measuring a partially-inflated state.

**The RAM meter reports app and children separately.** It previously summed the whole tree, so
~230 MB of webview sat on Clipline's own figure — during this work a WebView2 playback spike of
+110 MB read as a ring leak. Labelled "child", not "webview", because the walk also catches the
`ffmpeg.exe` child on the CPU encoder path.

Sharp edges found along the way:

- **`encoder_label` discards `EncoderApi`** — MFT and FFmpeg both render `AMD AMF · H.264`. An
  `encoder_selected` diagnostic now logs api/backend/codec. This machine resolves `api=Mft`, so
  the planned per-frame readback work (`nv12.rs`, `cpu_video.rs`) is **skipped**: frames stay on
  the GPU. Revisit only if the FFmpeg path becomes a default.
- **The meter cannot measure hidden-state savings** — `main.js` only polls while
  `!document.hidden`. Acceptance needs an external harness.
- **Measuring memory: pick the right metric.** Committed private bytes do not move when Windows
  trims a hidden process, so they cannot distinguish "decommitted" from "paged out"; private working
  set shows the resident change. Record **both**. A process-tree walk also needs a creation-time
  check, or PID reuse sweeps in unrelated processes — this machine runs ~19 `msedgewebview2`
  processes belonging to other apps, and an early harness reported an impossible 3,886 MB tree.
  The validated implementation is `scripts/measure-hidden-webview-memory.ps1`.
- **The in-app child-memory line does *not* have that PID-reuse protection.** `memory.rs` builds
  the tree from bare PID/parent-PID entries and then queries bare PIDs, so the child line and the
  legacy summed total can transiently include unrelated processes. The root-process headline — the
  number the meter now leads with — is unaffected. Pre-existing, but newly user-visible: worth a
  follow-up applying the harness's creation-time check to `child_process_ids_from_entries`.
- **Release still carries ~191 MB of IMAGE mappings** (debuginfo plus mapped system/WebView2
  DLLs), barely below debug's 205 MB. File-backed and shared, so it does not inflate private bytes.

Known-unwired, found but deliberately untouched: the buffer crate implements and tests the
"don't re-clip overlapping footage" smart mode (`exclude_before_s`), but the only `save_replay` call
site passes `None` (`service.rs:2267`), so consecutive saves overlap. That is a product decision,
not memory work.

The shell is **rail-only** — `ui/index.html` hardcodes `class="app rail"` and `styles.css` calls it
"the only mode now". Verify meter changes against the 64px rail; the wide-sidebar rules are vestigial.

Investigated and **not** a leak: `ENRICHMENT_PASSES` (`osu_api.rs`) is a per-root single-flight
lease registry removed on `Drop`, not an unbounded per-clip set. Bounding it would break the
single-flight behaviour it exists to provide.

## Checkpoint (2026-07-24): canonical public clip share URLs

Cloud upload records now treat `remote_clip_id` as authenticated remote identity and `remote_url`
strictly as the server-issued public share URL. Upload progress never synthesizes
`{public_origin}/clip/{clip_id}`; after processing, and again after the upload flow changes
visibility, the client reads `GET /api/v1/clips/{clip_id}` and persists
`ClipDetailResponse.public_url` verbatim. Public and unlisted clips therefore copy the canonical
`/c/c_...` URL used by unfurled Discord embeds. Private detail responses clear the saved URL, and
settings normalization removes both stale private URLs and legacy synthesized owner routes,
including routes saved under a previously configured host.

Private clips still remain in the Cloud library and dedupe against later upload attempts because
those behaviors key on `remote_clip_id`, not shareability. Their UI offers the authenticated
**Open cloud page** action but hides copy-link affordances and labels the missing public link
explicitly. Progress events omit absent `remote_url` fields so byte/status updates cannot erase a
freshly synchronized share URL. The authenticated `/clip/{clip_id}` route remains isolated to the
native open-page command and is never stored or copied as a share URL.
Native/API, settings-migration, DOM-free Cloud/player, and UI contract regressions cover the
transition matrix. The PR #105 Greptile follow-up also keeps a URL-less public/unlisted visibility
response in recoverable `uploaded_processing` state when the canonical detail refresh fails,
instead of terminally recording a public upload with no share action. Workspace tests and
fresh-cache warning-denied Clippy are green; a live Cloud upload plus Discord unfurl remains the
final deployment-dependent acceptance check.

## Checkpoint (2026-07-23): Nightly 0.1.41

Nightly 0.1.41 contains PR #103's WASAPI endpoint-loss recovery and PR #104's private diagnostic
reporting workflow. Recoverable output, process-loopback, and microphone endpoint invalidations now
re-activate in place without aborting the recorder, reuse process identity safely, preserve A/V
timing through the outage, and emit bounded lost/recovered diagnostics.

Clipline now keeps bounded structured desktop logs, captures panic and frontend failures, and
provides a Settings > Support workflow for preparing, previewing, saving, discarding, and explicitly
submitting a sanitized diagnostic bundle. Reports exclude recordings, credentials, and raw settings,
remain local until the user confirms submission, and can only be sent to the compiled-in official
private intake endpoint. Review follow-ups cover redaction, staging cleanup, cancellation, retries,
upload validation, coherent UI state, and keyboard navigation. Both changes passed workspace tests,
fresh-cache warning-denied Clippy, Windows and Ubuntu CI, dependency security, and manual acceptance.

## Checkpoint (2026-07-23): WASAPI device-loss recovery

A mid-recording endpoint invalidation no longer aborts the recorder. Previously a single
`AUDCLNT_E_DEVICE_INVALIDATED` (0x88890004) from `GetNextPacketSize`/`GetBuffer` propagated as
`CaptureError::DeviceLost`, killed the service loop ("recording: capture device lost…"), and
failed a second time when shutdown drained the same dead client ("…additionally, finish: …").
Typical trigger: the default render endpoint re-enumerating (headphone/USB/Bluetooth
disconnect, monitor audio power-cycle, default-device switch). An invalidated `IAudioClient` is
permanently dead; only re-activation recovers it.

`WasapiPcmCapture` now stores an `EndpointTarget` (output/process/microphone plus device id) and
re-activates it on a 1 s retry cadence after a recoverable HRESULT (0x88890004, 0x88890010
service-not-running, 0x88890026 resources-invalidated). While the endpoint is dead, the existing
idle-desktop silence machinery covers the outage: delivery idleness exceeds the quiet grace, the
assembler advances with capped silence, and the first packet from the re-activated endpoint
re-anchors on its QPC timestamp — A/V sync survives the gap with no new timeline code. A dead
client is no longer drained while it waits, so repeated poll failures cannot slide the retry
deadline forward. Failed activation attempts schedule from their completion time, preserving the
full 1 s cadence even after a 1.5 s process-loopback timeout.

Process-loopback targets store the process creation time as an instance identity and will only
re-activate while both PID and creation time still match, preventing PID reuse from redirecting a
track to another process. Explicit output and microphone targets recover strictly on the endpoint
that actually activated at startup; default-device targets continue to follow the current default.
Contract violations (null buffer, sample overflow, decode failure) and non-recoverable HRESULTs
stay fatal; startup activation failures remain loud `Init` errors. `finish_packets` inherits the
same path, so shutdown never fails on a dead endpoint.

New diagnostics land in the log: `wasapi_device_lost` (source, hresult, rate-limited at 30 s)
and `wasapi_device_recovered` (outage_ms). Neutral tests cover the `DeviceReactivation` state
machine, HRESULT classification, `DrainFailure` mapping, and diagnostic display; a live device
test (CI-skipped on runners) simulates invalidation and proves the endpoint swap mid-capture.
Review regressions additionally cover non-sliding deadlines, post-attempt retry scheduling,
process identity, strict recovery selection, and startup fallback target resolution. Workspace
tests, live-device capture tests, and fresh-cache warning-denied Clippy are green.
Plan: `docs/superpowers/plans/2026-07-23-wasapi-device-loss-recovery.md`.

## Checkpoint (2026-07-23): Nightly 0.1.40

Nightly 0.1.40 contains PR #102's complete full-session GOP-timing fix. Finite GOP samples are
quantized cumulatively, and each fragment now allocates from the MP4 writer's actual monotonic
frontier toward its requested absolute endpoint. Repeated same-sign rounding ties therefore get
absorbed by later representable samples instead of accumulating into another two-tick backward
decode-time request.

Crowded, duplicate, and locally jittering finite timestamps retain every encoded dependency and
degrade to positive MP4 durations without terminating capture or the replay ring. Seal validation
also completes before pending video is taken or audio is drained, so an invalid seal cannot silently
drop a GOP. Deterministic regressions cover repeated cross-GOP ties, multiple 100 ns gaps, crowded
timestamps, local regressions, and failed-seal A/V preservation. The independent final review
approved the remediation with no blocking findings.

## Checkpoint (2026-07-22): boundary-constrained GOP quantization

Nightly 0.1.39 narrowed but did not eliminate the full-session decode-time failure. Two positive
100 ns-style intervals in one GOP each remained shorter than one 90 kHz tick, so independently
flooring both intervals advanced the locally accumulated GOP frontier by two ticks while the next
GOP retained its absolute start. The existing writer tolerance correctly rejected that `3602` to
`3600` backward movement.

Finite GOP seals now quantize cumulative sample boundaries within the configured video timescale.
Every MP4 sample keeps a nonzero duration, ticks are reserved for every remaining sample, and a
normally spaced final sample lands on the sealing keyframe boundary by construction. Crowded or
slightly backward finite timestamps retain every encoded dependency and minimally extend the span
instead of terminating capture or the replay ring.

PR #102 review found that independent per-GOP rounding could still accumulate across many
boundaries: accepting a one-tick overlap left the writer frontier stale, and a later boundary could
eventually be two ticks behind. Fragment samples are now quantized against their requested absolute
endpoint while allocating from the writer's actual frontier, so each representable GOP absorbs
earlier rounding drift. The capture timeline never asks the strict MP4 writer to move backward.
Seal validation also runs before pending video is taken or audio is drained, preventing a failed
seal from silently losing a GOP. Regressions cover repeated cross-GOP ties, two adjacent 100 ns
gaps, crowded timestamps, independent sub-tick jitter, and preservation of pending A/V state.

## Checkpoint (2026-07-22): Nightly 0.1.39

Nightly 0.1.39 contains PR #101's full-session finalization fix. Encoded video intervals shorter
than 100 us now retain their representable timing down to one configured MP4 timescale tick, so a
valid tightly spaced or variable-refresh-rate frame no longer creates an artificial two-tick
overlap at the next GOP boundary. The MP4 writer remains strict, the capture-side tolerance still
accepts only a one-tick rounding tie, and larger timestamp regressions continue to fail safely.

## Checkpoint (2026-07-22): sub-millisecond full-session GOP boundary

A Nightly 0.1.38 full-session recording failed at stop with video track 0 attempting to move from
decode tick 4,051,257 back to 4,051,255. The earlier one-tick boundary fix correctly covers
independent quantization ties, but the pipeline also floored every adjacent video interval at
100 us. A valid interval between one 90 kHz tick and that floor was lengthened within its GOP; the
next GOP retained its absolute start stamp and could therefore appear several ticks earlier.

Sealed video samples now use one configured video-timescale tick as their minimum positive
duration, matching the MP4 format's actual representable floor. The MP4 writer remains strict, and
the capture-side tolerance still accepts only a one-tick rounding tie, so real regressions of two
ticks or more are not hidden. A deterministic full-session fixture reproduces the reported
two-tick failure with adjacent frames seven ticks apart, verifies the stored interval remains seven
ticks, finalizes the file, and retains the existing larger-regression guard coverage.

## Checkpoint (2026-07-21): Nightly 0.1.38

Nightly 0.1.38 contains PR #100's recorder and review quality-of-life release. It adds an optional
games-only recorder pause with a durable Waiting state, explicit restart-as-administrator handling
for elevated games, immediate opening of newly exported clips, and fullscreen review playback. The
follow-up review remediation makes recorder transitions generation-safe, replays startup Waiting
state after frontend readiness, and preserves accurate private-working-set RAM sampling across
normal/elevated launches and older supported Windows builds.

## Checkpoint (2026-07-21): PR 100 review remediation

All five unresolved PR 100 findings are addressed. Recorder status events are now accepted only
from the currently installed service generation, so late stopped/recording events cannot overwrite
the intentional games-only `Waiting` state after either game detection or a settings restart.
Committing a waiting settings transition always advances the generation, including the no-sender
race where a detector restart is already spawning. The frontend readiness handshake also replays
the durable waiting status after its listeners exist, eliminating the startup-only lost event.

The RAM sampler keeps the low-privilege `PROCESS_MEMORY_COUNTERS_EX2` fast path but falls back to
the prior `VirtualQueryEx` / `QueryWorkingSetEx` resident-private-page walk when EX2 is unavailable
on older supported Windows builds. Child processes request `PROCESS_VM_READ` only for that fallback.
New runtime race, readiness replay, UI contract, and memory fallback regressions pass; the full
workspace test suite and a fresh-cache warning-denied workspace Clippy pass are green.

An independent follow-up review found one remaining non-blocking race in manual recorder start:
the Waiting notification was emitted after releasing the runtime lock without re-checking state.
`start_recording` now queries the durable Waiting state immediately before emitting, so a game that
starts a service in that gap prevents the stale Waiting update. A structural regression protects
the guard; workspace tests and fresh-cache warning-denied Clippy remain green.

## Checkpoint (2026-07-21): elevation decision and privilege-invariant RAM meter

The elevated-game warning now requires an explicit button choice. Backdrop clicks and Escape no
longer dismiss it; `Restart as Administrator` and `Not Now` remain available, while the dialog can
still disappear when the elevated game itself is no longer active.

The apparent administrator-mode RAM jump was a measurement-permission bug rather than evidence of
a duplicate Clipline process. The old sampler requested `PROCESS_VM_READ` and silently omitted
sandboxed WebView2 children during a normal launch, then counted them once elevation granted the
read. It now uses `K32GetProcessMemoryInfo`'s `PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`
through `PROCESS_QUERY_LIMITED_INFORMATION`. A live normal-integrity probe succeeded against the
WebView2 renderer, so the same process-tree private working set is visible before and after an
administrator restart. Focused memory and elevation-dialog regressions pass. The workspace suite
passes apart from the VM-only live WGC frame test timing out twice, and a fresh-cache workspace
Clippy pass is clean. That WGC timeout is unchanged capture-device behavior and does not exercise
the modal or memory sampler.

## Checkpoint (2026-07-20): recorder and review quality-of-life bundle

Four requested workflow features are implemented. Settings > Games now has an opt-in `Pause
recorder when no game is open` toggle, defaulting off for legacy and new settings. With automatic
game detection enabled, the recorder remains armed in a distinct `Waiting` state without owning a
capture/encode service; Save Replay is disabled until an enabled game appears, game entry starts a
fresh buffer, and game exit stops the active run instead of falling back to desktop capture. The
service generation guard also owns waiting notifications, so a concurrent manual stop cannot be
overwritten by a stale policy transition.

The elevated-game warning again offers an explicit `Restart as Administrator` action. Ordinary
launches remain `asInvoker`, UAC cancellation keeps the normal process and retry UI alive, and a
successful launch uses only the current executable plus an exact parent PID/creation-time handoff
before the elevated child enters Tauri. This is a per-launch choice and the dialog warns that the
rolling replay buffer resets.

Successful trim/play exports now show an `Open clip` action next to the transient export status;
the action opens the exact result already inserted into the library cache. The review transport
also has fullscreen enter/exit controls backed by the WebView fullscreen API, with `F` toggling and
Escape reserved for leaving fullscreen before the existing close-review shortcut.

Focused settings, runtime-state, Windows handoff, player-core, and 82 UI-contract tests pass. The
full workspace test suite passes, including the native device-aware suites, and fresh-cache app
Clippy plus workspace Clippy pass with warnings denied. Native interaction acceptance remains for
the four user-facing flows.

## Checkpoint (2026-07-21): Nightly 0.1.37

Nightly 0.1.37 is the first updater build containing PR #89's combined audit remediation and the
follow-up capture, replay, cloud, and review fixes. The release is built from the synchronized
`main` / `develop` promotion point after workspace tests, warning-denied Clippy, Windows and Ubuntu
CI, RustSec, and manual replay/audio verification passed.

## Checkpoint (2026-07-21): second PR 89 review pass

The presigned object-upload client now refuses every redirect, matching the authenticated/control
clients. A 307 regression proves a reusable PUT body is not forwarded to the redirect target; the
direct-upload path falls back normally on the returned non-success response.

WASAPI's discontinuity fade no longer spends its 40 ms ramp on digital-silence pairs before the
first live sample in a mixed packet. Fully silent buffers and cross-buffer fades retain their
existing behavior. The native media-folder picker keeps the canonical path for authorization but
returns a user-facing path without Windows `\\?\` / `\\?\UNC\` prefixes. Local Library refreshes
canonicalize their unchanging media root once, while every individual asset remains independently
canonicalized and checked beneath that root before exact WebView scoping.

The review's proposed audio-sidecar rate nudge remains intentionally rejected: commit `e7ca91e`
implemented it and `a85ceae` removed it after audible rate oscillation. Mid-session settings saves
also continue refusing to overwrite an externally corrupted file; startup quarantine/recovery is
the deliberate data-preserving boundary. The three retry backoffs remain separate because their
jitter, caps, and status semantics differ.

Focused regressions, the full workspace test suite, and fresh-cache warning-denied workspace Clippy
pass.

## Checkpoint (2026-07-21): PR 89 review regressions

Seven actionable PR review findings are fixed. Settings saves continue when the optional low-level
save hook failed to install, while hotkey syntax is still validated. WASAPI keeps a requested QPC
anchor across packets with missing or invalid timestamps and consumes it only when a finite
timestamp arrives.

The storage ownership boundary now includes a narrow pre-marker migration signal: only MP4s using
Clipline's generated `clip_<timestamp>[_attempt]` or `session_<timestamp>[_attempt]` names are
adopted without a sidecar. This restores quota accounting/GC for legacy replays and recovery for
legacy `session_*.mp4.recording` files while arbitrary unmarked MP4s remain untouched. Recovered
legacy recordings receive an ownership marker before finalization.

Clipboard sharing replaces only `CF_HDROP` and no longer empties the entire clipboard before the
new handle is accepted. A failed Cloud tab refresh remains non-authoritative so cached completed
uploads stay visible. Cloud duplicate detection now hashes the requested payload first and skips
only an exact local clip ID; changing audio selection or replacing media at the same path starts a
new upload, while exact re-uploads still return the completed record.

Focused regressions and the full workspace test suite pass. Fresh-cache warning-denied workspace
Clippy is clean.

## Checkpoint (2026-07-20): one-tick full-session GOP boundary overlap

A full-session writer failed after roughly 86 seconds with video track 0 attempting to move from
decode tick 7,731,609 back to 7,731,608. Segment sample durations are quantized relative to each
GOP while the next GOP start is quantized from the absolute recording origin. At an exact rounding
boundary those equivalent timestamps can differ by one 90 kHz tick (about 11 microseconds).

The MP4 writer remains strict about backward decode time and now exposes its current per-track
frontier. The capture pipeline alone treats a one-tick overlap as a rounding tie and keeps the
already-written frontier; regressions of two ticks or more still fail. Regression coverage writes
the observed adjacent-segment shape through the full-session path and separately proves that the
larger-regression guard remains intact.

## Checkpoint (2026-07-20): legacy cloud upload path identity

Completed cloud records created by older builds can contain canonical Windows paths such as
`\\?\D:\Videos\...`, while the local library reports the same clip as `D:\Videos\...`. Exact
frontend path comparison hid the uploaded visibility badge, made cloud entries appear local-only,
and exposed the upload action again. Local/cloud pairing now uses a shared Windows-aware path
comparison that strips the verbatim prefix, normalizes separators, and compares Windows paths
case-insensitively without changing POSIX semantics.

The backend applies the same identity rule when finding, replacing, and removing upload records.
An upload request for a completed record now returns that existing record before any media transfer,
with a second local-clip-ID check after hashing as defense in depth. Regression coverage includes
legacy verbatim paths, cloud-library availability, frontend wiring, and duplicate-upload prevention.

The Cloud library tab starts a forced server request as soon as it is selected. While that request
is active and after it succeeds, the server response is authoritative: finalized local upload
history absent from the response is no longer rendered as generic, broken cloud cards. Active and
still-processing upload records remain visible until the server begins returning them.

## Checkpoint (2026-07-20): semi-static capture inflated video PTS

Direct frontier measurement overturned the audio-clock diagnosis below. Two replay saves taken
737.28 wall-clock seconds apart advanced the video frontier by 741.02 seconds (`1.00507x`) but the
audio frontier by 737.44 seconds (`1.00021x`). Independent five-minute probes measured both raw
MOTU endpoints at only +32 ppm versus QPC and the production `WasapiLoopback` sources within one
Opus packet of wall time. League/game sessions with sustained real frames were audio-perfect;
idle-desktop and test captures accumulated roughly 0.3--0.5% apparent audio lead. The audio path,
MOTU clock, MP4 muxer, replay ring, and players are not the source of this drift.

The defect was `CadencedCapture` in `apps/clipline-app/src/service.rs`. Timeout duplicates advance
on a synthetic `1/fps` grid. When a backend returned before its requested timeout, the handler
still emitted a full video cadence step and reset its wall anchor to `now`. Stale real-frame retries
made that path repeat on semi-static content, so video PTS advanced faster than wall/QPC time. A
moving game regularly supplied accepted QPC-stamped frames and hid the ratchet by re-anchoring it.

Premature timeouts now remain timeouts until the existing cadence deadline. They neither emit a
duplicate nor reset the wall anchor. Once a real wall interval has elapsed, duplicate PTS still
advance on the configured grid, catch up across missed intervals, reuse the latest captured
texture, and remain monotonic. A regression reproduces the failure: 120 one-millisecond early
returns previously advanced PTS by 2.000 seconds in only 0.181 seconds; video PTS is now bounded by
elapsed wall time.

Plan commit `fc767ef`; implementation `aeeb7b0`. The 422-test app suite and the full workspace pass,
including serial real-device WGC, DXGI, WASAPI, MFT, shared-clock, and FFmpeg tests. Warning-denied
workspace Clippy and clean-cache app Clippy are clean. Manual acceptance is a ten-minute
idle-desktop run followed by multiple 30-second replays, then a moving game test. Both audio tracks
should reach the video tail within normal one-frame/Opus headroom with no crackle, startup
transient, or keyframe regression.

> The next two checkpoints record superseded audio-clock hypotheses and failed experiments. Keep
> them only as history; the direct video/audio frontier measurements above are authoritative.

## Checkpoint (2026-07-20): QPC servo rejected and rolled back

Manual testing rejected the continuous QPC audio clock servo. After the recorder had been running
for roughly 53 minutes, `clip_1784585886.mp4` contained 30.000 seconds of video but only 25.540
seconds of Output Audio and 25.520 seconds of Microphone audio. The same run logged repeated WASAPI
data discontinuities. The one-packet servo therefore amplified real device interruptions into
multi-second audio loss and made synchronization dramatically worse.

The servo implementation has been removed and WASAPI packet placement restored exactly to the
previous nominal-cadence path: QPC anchors the first packet and post-idle/discontinuity recovery,
while continuously delivered PCM retains every sample. Do not revive the resampling approach
without first adding raw packet-QPC/sample-count telemetry and testing a controlled synchronized
A/V fixture over a long-running buffer. The restored 204-test capture suite, including hardware
device tests, passes.

## Checkpoint (2026-07-20): continuous QPC audio clock servo

The nominal-cadence follow-up did not fix A/V sync. In `clip_1784581736.mp4`, video lasts exactly
30.000 seconds while Output Audio ends at 29.618 seconds and Microphone at 29.598 seconds. The
captured source was a synchronized YouTube osu! video, which made independent measurement possible:
cross-correlation of audio spectral onsets against gameplay-region frame changes placed audio
roughly 350--400 ms before video. Whole-section and two separate active-play windows all peaked
near -367 ms, matching the missing tail and the user's VLC/Clipline observation.

WGC `SystemRelativeTime` and WASAPI packet QPC are timestamps on the same synchronization clock.
Keeping only the first audio anchor and then advancing at nominal 48 kHz let device-clock error
accumulate across the full recorder uptime; a later 30-second replay selected earlier audio content
and omitted its matching tail. Audio now holds one real packet for QPC lookahead and resamples it to
a **cumulative** shared-clock sample frontier. Fractional device intervals therefore do not round
into long-running drift. Half-open interpolation uses the following packet's first stereo pair at
the boundary, avoiding forced packet endpoints and the periodic holes from discontinuous gap fill.

The pending packet remains a hard silence-synthesis frontier. Actual delivery idle flushes after
100 ms, terminal drain flushes immediately, timestamp-error input falls back to contiguous PCM,
and explicit device discontinuities flush/reset before the existing 40 ms onset fade. Regressions
cover cumulative 514.4-pair clock intervals, cross-packet waveform continuity, and finite idle
flush. The 205-test capture suite (including WGC, DXGI, WASAPI, MFT, shared-clock, and FFmpeg device
tests), workspace tests, warning-denied workspace Clippy, and clean-cache capture Clippy pass.

Plan commit `ca62bda`; implementation `c332e2d`. Restart Clipline, let the buffer run for at least
two minutes, then save another synchronized-source replay and compare its beginning/end in both VLC
and Clipline. Also listen for any return of periodic crackle.

## Checkpoint (2026-07-20): nominal WASAPI cadence and encoded MFT keyframes

The next successful 30-second replays proved that the crackle fixes had introduced progressive A/V
lead: `clip_1784530928.mp4` has 30.100 seconds of video but only 29.700 seconds of Output Audio and
29.680 seconds of Microphone audio, and the user confirmed sound arrived before picture. The
one-packet-lookahead path was converting each 512-pair MOTU packet to its roughly 510-pair QPC
interval. That removed real PCM continuously and compressed about 0.4 seconds out of each 30-second
track.

Continuous WASAPI packets now retain every device sample and append at the nominal 48 kHz cadence.
QPC is used only for the first anchor, after 100 ms of actual device-delivery idleness, or for an
explicit `DATA_DISCONTINUITY`. Quiet loopback still receives finite synthetic silence, idle resume
still gets the bounded late-recovery fade, terminal drain remains immediate, and no timestamped
packet is held back. Neutral regressions reproduce the observed 512-pair packets on 510-pair QPC
steps and require all 153,600 pairs to span 3.2 seconds exactly.

The same long-running recorder later hit the ten-second pending-GOP safety bound. The AMD H.264 MFT
path classified keyframes only from `MFSampleExtension_CleanPoint`, although the encoded H.264 IDR
NAL is the authoritative signal and some hardware MFT output omits the optional flag. MFT packets
now accept either CleanPoint or an encoded IDR, matching the FFmpeg path. The ten-second/byte limits
remain unchanged, so a genuinely stalled encoder is still bounded instead of consuming memory.

Plan commit `bb30ed1`; audio implementation `1fe0ce9`; keyframe implementation `93c3d5f`. The
204-test capture suite, including real WGC, DXGI, WASAPI, MFT, shared-clock, and FFmpeg device tests,
passes, as do workspace tests, warning-denied workspace Clippy, and clean-cache capture Clippy.
Retest a fresh 30-second replay with a simultaneous visual/sound cue near both ends, then leave the
buffer running and save multiple replays to exercise repeated keyframe boundaries.

## Checkpoint (2026-07-20): repeat replay save and review-audio EOF

The first crackle-free replay, `clip_1784529665.mp4`, exposed two follow-on boundary bugs. Its video
is exactly 30.000 seconds, while Output Audio ends at 29.655 seconds and Microphone at 29.635 seconds.
The audio-only review sidecars preserve those endpoints. During the remaining video tail, the review
timer saw each ended audio element paused and called `play()` again; WebView restarted it from zero,
so roughly the first 350 ms of audio played at the end. VLC correctly remained silent.

The sidecar synchronization policy now receives each element's duration and ended state. An ended
sidecar stays exhausted while video is beyond its duration, but a seek back inside the sidecar range
seeks and resumes it normally. A pure regression covers both decisions and the UI contract requires
the live transport state to be wired into the policy.

The next Save Replay failed with `media sample timestamp precedes recording origin`. Continuously
delivered WASAPI audio can trail video and be sealed into a later GOP, but replay materialization
filtered pre-origin audio only from the first selected segment. Origin filtering now visits every
selected segment and every audio track before fragment timestamps are built. A two-segment fixture
places stale audio in the later segment and verifies exact sample/data removal plus timestamp advance.

Plan commit `cf0083d`; player implementation `b0f306a`; replay implementation `5147791`. All 89
player-core tests, 78 UI contracts, 206 capture tests, workspace tests, warning-denied workspace
Clippy, and clean-cache app/capture Clippy pass.

Retest the existing first replay through its final second in Clipline, seek back from EOF, then save
at least two new replays from one continuously running buffer. Both new saves must finalize.

## Checkpoint (2026-07-20): continuous WASAPI delivery no longer becomes synthetic silence

VLC reproduced the crackle in `clip_1784527236.mp4`, proving the artifact was encoded rather than a
review-player problem. Typed telemetry on the configured MOTU M Series `Out 1-2` and `In 1-2`
tracks showed recurring complete-packet late recovery: each event corrected 10--11 ms and both
sources accumulated roughly 150 ms per 30 seconds. The five-millisecond recovery fade consequently
became a periodic encoded level hole during otherwise continuous audio.

WASAPI capture now holds one timestamped chunk, interpolates it to the following QPC interval, and
treats pending real PCM as a hard frontier for poll-time silence. Crucially, the fallback flush is
based on 100 ms with no device packet arriving, not on packet timestamp age: this MOTU driver reports
a source timeline that drifts behind video even while samples arrive continuously. A genuinely quiet
loopback still flushes finitely, stream finish still flushes immediately, and the discontinuity/late
fade remains available only for actual startup, idle resume, and device discontinuities.

Neutral fixtures cover the observed 512-sample/510-sample interval, endpoint preservation, genuine
timestamp gaps, the pending-real-audio synthesis frontier, finite idle flush, and 300 consecutive
chunks without a packet reanchor. The real output-plus-microphone build ran for 45 seconds with zero
`wasapi_late_audio_reanchored` events; only the two expected startup discontinuities appeared. The
205-test capture suite, workspace tests, warning-denied workspace Clippy, and clean-cache capture
Clippy pass. Plan/telemetry commits begin at `e06752d`; core implementation commits are `de9b804`,
`ec70d82`, and `a2fb2e3`.

Retest with a fresh recording of at least one minute while game output and microphone remain active,
then save a 30-second replay and listen in VLC. The old MP4 remains unchanged and will still crackle.

## Checkpoint (2026-07-20): review sidecar rate artifacts

The fresh replay `clip_1784527236.mp4` still sounded crackly throughout in Clipline. Its two Opus
packet timelines are continuous, decoded samples have no impulses at two-second GOP boundaries,
and the two generated review sidecars are packet-for-packet stream copies of the source tracks.
Their encoded-packet SHA-256 hashes match exactly, ruling out replay materialization, muxing, capture,
and sidecar extraction as the source of this symptom.

The review transport checked each hidden audio element every 500 ms and changed its playback rate
to 0.95x or 1.05x whenever ordinary drift exceeded 25 ms. Returning inside the deadband restored
1.00x, so WebView continuously time-stretched two independent Opus decoders. Ordinary playing drift
now keeps the video's requested playback rate. Forced seeks, paused alignment, invalid-sidecar
recovery, and gross drift over 500 ms still seek; selected-track routing, mute/volume, preparation,
and lifecycle behavior are unchanged. Focused sidecar tests, workspace tests, warning-denied
workspace Clippy, and clean-cache app Clippy pass. Plan commit `814e4ee`; implementation commit
`a85ceae`.

Retest the same `clip_1784527236.mp4` in Clipline with both tracks, Output only, and Microphone only;
a new recording is not required. Also seek while playing/paused and change playback speed. If the
same file still crackles, compare it in an external player before changing capture again.

## Checkpoint (2026-07-20): smooth WASAPI late recovery

The 30-second replay `clip_1784525638.mp4` began cleanly after the discontinuity fade, but crackled
throughout. Its Opus packet timelines are continuous; decoded PCM instead contains isolated deep
10 ms holes (about 40 dB on Output Audio near 28.27 seconds and 21 dB on Microphone near 23.64
seconds). Recorder diagnostics repeatedly reported `wasapi_late_audio_reanchored` every two to
three seconds. When a quiescent endpoint resumed behind already-committed synthetic silence, the
late-buffer recovery correctly retained the complete live chunk but joined an arbitrary waveform
sample directly to digital silence, creating a hard audible edge.

Live experiments with both 30 ms and 60 ms normal-poll allowances produced the same recovery cadence,
proving a fixed timeout cannot outwait endpoints that stop delivering while quiet. Normal capture
therefore keeps 30 ms of active-delivery headroom, and every actual synthetic-silence-to-live
recovery now receives a five-millisecond linear fade. The fade retains every live sample, reaches
full amplitude inside the first Opus frame, and leaves following samples untouched. Stream finish
separately waits three Opus frames, drains only real buffered audio within the video boundary, and
does not synthesize tail silence. Regressions cover the fade shape and sample retention, poll
horizon, and terminal-only audio. The real shared-clock hardware test passed with 20.0 ms maximum
segment skew and total drift, inside the 45 ms contract. The 200-test capture suite, workspace
tests, warning-denied workspace Clippy, and clean-cache capture Clippy pass. Initial plan/terminal
drain commits `1b13651`/`58109ac`; final plan/implementation commits `565954e`/`b029b80`.

Retest a fresh replay of at least 30 seconds with Output Audio and Microphone active throughout.
Listen from start to finish with both selected, then each track alone. The old file is unchanged and
will retain its encoded holes and hard boundaries; only recordings made by this build receive the
smoothed late recovery.

## Checkpoint (2026-07-20): WASAPI discontinuity onset fade

The next 188-second full session `session_1784524668.mp4` contained a loud sound at its beginning.
Both Opus streams are structurally continuous, but Output Audio begins at 11.687 ms with a non-zero
broadband transient: the first 20 ms peaks around -24.5 dBFS and decays by roughly 30 dB over the
following 60 ms. Recorder diagnostics show `wasapi_data_discontinuity` on both sources at the exact
05:17:48 recording start, confirming that the abrupt source boundary was encoded into the file.

WASAPI capture now applies a 40 ms linear stereo fade after conversion, resampling, and configured
gain. The fade is armed at capture startup and re-armed before each packet marked
`DATA_DISCONTINUITY`; explicit digital-silence buffers do not consume it. Timestamps, sample counts,
gap filling, late-buffer recovery, Opus framing, and diagnostics are unchanged. The neutral
regression covers a two-buffer ramp, digital-silence deferral, steady-state pass-through, and
re-arming. The capture suite, real shared-clock device test, workspace tests, warning-denied
workspace Clippy, and clean-cache capture Clippy pass. Plan commit `475a5eb`; implementation commit
`7920ad0`.

Retest a new full session with Output Audio and Microphone enabled, stop after at least ten seconds,
and replay 0:00 several times. The old file remains unchanged and will still contain its encoded
transient; only recordings made by this build receive the discontinuity fade.

## Checkpoint (2026-07-20): smooth multi-track review audio synchronization

The follow-up 74-second full session `session_1784523792.mp4` was mostly audible after the delayed
WASAPI recovery, but multi-track playback stuttered at exactly two seconds. Both Opus tracks have
continuous 20 ms packets and continuous decoded PCM through that boundary, so the saved media is
intact. The default review selection enables Output Audio and Microphone, which makes the player
extract and run two independent audio sidecars alongside the video element.

The review player compared each sidecar clock with video every 500 ms and hard-seeked the audio
element whenever ordinary drift exceeded 100 ms. That turned natural WebView media-clock drift into
an audible skip or repeated fragment. Playing sidecars now use bounded +/-5% rate correction outside
a 25 ms deadband and return to the requested video rate when aligned. Hard seeks remain for explicit
seeks, paused alignment, invalid sidecar clocks, and gross drift over 500 ms. The pure player
regression failed under the old behavior and covers correction in both directions plus every
hard-seek boundary. Focused tests, workspace tests, warning-denied workspace Clippy, and clean-cache
app Clippy pass. Plan commit `3abaf7c`; implementation commit `e7ca91e`.

Retest the reported file from the beginning with both tracks selected, then let it play for at least
one minute. Confirm the two-second stutter and periodic skips are gone. Seek while playing and
paused, and toggle Output only, Microphone only, both, and mute; each selection should remain synced.

## Checkpoint (2026-07-20): delayed WASAPI audio recovery

A real 989-second League full-session recording exposed both enabled audio tracks stuttering into
permanent silence. FFprobe confirmed a valid 59,332-frame H.264 video and two complete 49,458-packet
Opus tracks, ruling out truncation or missing mux samples. Output contained real audio only around
7.40--13.74 seconds and microphone only during the opening seconds; the rest decoded as exact
digital silence. Clipline logged no device-loss error, and the original 995 MB session and its
sidecars were inspected read-only and remain untouched.

The finite WASAPI poller advances a quiet source with synthesized silence to keep it aligned with
video. With only one Opus frame of delivery allowance, a delayed real buffer could arrive entirely
behind that synthetic frontier. The assembler discarded it, the next video poll synthesized more
silence, and a consistently delayed endpoint could never catch up; partial overlap caused the
audible stutter before lockout.

The assembler now distinguishes synthetic advancement from genuine duplicate/late buffers. When
silence has overtaken live audio, it preserves the complete real chunk at the current monotonic
position and retains that one timestamp correction for following chunks. Late chunks without a
synthetic advance keep the prior trimming behavior. A typed, per-source, 30-second-rate-limited
`wasapi_late_audio_reanchored` diagnostic records the correction in milliseconds. Deterministic
partial- and full-overlap fixtures failed under the old behavior and now preserve every live sample.
The real shared-clock hardware test passed with 16.6 ms maximum segment skew and 43.3 ms total
drift, inside the existing 45 ms contract. Capture tests, workspace tests, warning-denied workspace
Clippy, and clean-cache capture Clippy pass. Plan commit `71e9977`; implementation commit `65f45ff`.

Retest a five-minute full session with output and microphone activity near the beginning, middle,
and end, plus one replay save. Confirm neither track stutters into silence, both remain synced, and
any `wasapi_late_audio_reanchored` log line is rate-limited and followed by audible recording.

## Checkpoint (2026-07-20): replay audio-origin save

Manual replay acceptance after the full-session startup fix exposed the same
`media sample timestamp precedes recording origin` invariant at a different boundary. Replay save
rebases the MP4 timeline to the first selected video GOP, but an indivisible 20 ms Opus packet can
begin before that GOP's keyframe and end after it. That packet is correctly retained across GOPs
for full-session continuity, yet it has a negative timestamp when its later GOP becomes the first
segment of a replay.

Replay materialization now removes complete audio samples from only the first selected segment
while their start precedes the selected video origin, then advances that track's start by the exact
removed durations. Ring contents, full-session muxing, later replay segments, delayed/gapped audio,
and the MP4 writer's negative-timestamp validation remain unchanged. A deterministic fixture puts
the replay keyframe at 1.51 s inside the 1.50--1.52 s Opus packet: it reproduced the production
error before the fix and now drops exactly that packet, starts audio at 1.52 s, and finalizes the
replay. Capture tests, workspace tests, warning-denied workspace Clippy, and clean-cache capture
Clippy pass. Plan commit `47cd9cc`; implementation commit `c91d805`.

Retest Save Replay with system or microphone audio after capture has run longer than one GOP.
Confirm the warning does not recur, the clip appears in Library, and playback begins cleanly with
synchronized audio.

## Checkpoint (2026-07-19): full-session audio-origin finalization

A real full-session stop exposed `media sample timestamp precedes recording origin`; the non-empty
`.mp4.recording` was preserved as designed. The recorder defines its timeline at the first encoded
video packet and already drops engine-init audio lead-in, but the predicate retained an indivisible
20 ms Opus packet when it began before that video origin and ended after it. The asynchronous
full-session writer then correctly rejected the packet's negative relative timestamp and reported
the failure at finalization.

Startup-audio filtering is now shared by both first-keyframe and GOP-seal paths and retains only
packets whose start is at or after the video origin, with the existing sub-nanosecond tolerance.
The packet that straddles the origin is dropped whole; later delayed and gapped audio timing is
unchanged. A deterministic 510 ms video-offset fixture reproduced the exact finalization error
before the fix and now produces a finalized MP4. Existing lead-in and delayed/gapped mux tests,
all workspace tests, warning-denied workspace Clippy, and clean-cache capture Clippy pass. The
reported preserved recording was not opened, renamed, or deleted. Plan commit `f563812`;
implementation commit `daff93a`.

## Checkpoint (2026-07-19): single-PUT uploads declare MP4 content type

The consolidated manual Cloud acceptance run found that a real single-PUT upload failed with HTTP
400: the server requires `Content-Type: video/mp4`. Clipline's chunked proxy path already declared
that media type, but its streamed single-PUT request sent only `Content-Length`. The existing mock
verified the body without constraining the header, so the divergence was not covered.

The single-PUT request now sends the same explicit MP4 content type, and the focused mock requires
it. Plan commit `92f05b6`; implementation commit `0d3475a`. The focused test failed before the
implementation and passes afterward. CI-mode workspace tests and warning-denied workspace Clippy
pass. The local real-device WGC shared-clock test separately failed twice because the hardware
encoder did not emit a keyframe before the existing ten-second pending-GOP bound; that capture
failure is unrelated to the HTTP-only change. Retest by uploading a small clip through a deployment
that selects `single_put` and confirm progress reaches processing/ready without the HTTP 400.

## Checkpoint (2026-07-19): immediate playback for newly exported clips

The first consolidated manual-acceptance run found one clear failure: a 30-second trim exported
from a 2.0 GB, 33:43 session completed with flat process memory (about 152--155 MB), but its newly
inserted Library card consistently showed WebView media error 4. The original session remained
intact and playable. This was an authorization race, not evidence of a failed large-file mux:
`list_clips` exact-scoped every discovered MP4 for Tauri's asset protocol, while `export_clip`
returned a new path and the renderer inserted it directly into the Library cache before another
scan could grant that path.

`export_clip` now receives the application handle, retains the validated configured media root,
and exact-scopes the completed MP4 before returning it to the renderer. A focused UI contract first
reproduced the missing command invariant and now requires that grant. The Library unit-test group
passes. Plan commit `d8226f6`; implementation commit `23f7aef`. All workspace tests,
warning-denied workspace Clippy, and clean-cache warning-denied app Clippy pass. Retest by exporting
a trim and opening its card immediately without refreshing or restarting; confirm metadata,
playback, seeking, and a second reopen all work and the source remains playable.

## Checkpoint (2026-07-18): explicit application module boundaries

The combined audit's L-14 is fixed with incremental, compatibility-safe module boundaries. The
largest application shells now delegate diagnostic-log ownership, media-root probing, clip naming,
and cloud cache identity to focused Rust modules with narrow parent-only APIs. Tauri command names
and externally visible behavior remain unchanged, while repository contracts prevent those domains
from being folded back into the command/service monoliths.

The renderer now enters through `bootstrap.mjs`, which explicitly imports frozen presentation,
player, and Cloud core surfaces before loading the remaining controller adapter. The classic
`PlayerCore` and `CloudCore` globals remain only as the Boa/gradual-migration compatibility layer.
Filename stems, marker-kind labels, month names, clip titles, and gallery day labels now share one
DOM-free presentation core. Its unified suffix policy strips MP4, MOV, MKV, and WebM consistently,
closing the observed local/cloud title disagreement.

Plan commit `e859f5d`; implementation commit `6c86a72`. Boa tests cover the shared suffix, marker,
and calendar policies; UI contracts require the module bootstrap and explicit imports; repository
contracts enforce all four Rust owners and reject the duplicated helpers. All 421 app tests, 88
player-core tests, seven repository contracts, 77 UI contracts, CI-mode workspace tests,
fresh-cache app Clippy, and warning-denied workspace Clippy pass. Computer Use verified the module
build in the nine-of-nine Library, General and disconnected Cloud Settings, and active review
playback. No new manual-only item remains.

## Checkpoint (2026-07-18): consolidated divergence-prone paths

The combined audit's L-15 is fixed. Memory and disk replay rings now share keyframe-window and
eviction planning, while `ReplayStorage` owns the remaining backend dispatch for metrics, window
loading, and insertion. Folder commands share one off-main-thread native dialog constructor while
retaining their distinct media-authorization rules. Game discovery no longer hides drift behind a
module-wide dead-code allowance.

Process-loopback activation reports a typed operation timeout, so recorder fallback no longer
classifies errors by display text. The MP4 walker and both trim readers share one overflow-checked
normal/large/terminal box-header decoder. All four fragment payload transports now share sample
validation, `moof`/`mdat` planning, chunk bookkeeping, decode-time advancement, and sequence commit;
only their payload I/O differs.

Plan commit `c6bbc94`; implementation commit `621c6dc`. Tests prove memory/disk eviction safety,
typed timeout classification, checked header boundaries, and byte-identical output across owned,
borrowed, single-source, and per-track-source MP4 writes. A repository contract rejects the blanket
allowance, duplicated dialog/header/state paths, timeout substring matching, and the FFmpeg codec
no-op. All 421 app tests, 18 buffer tests, 194 capture tests, 112 MP4 tests plus integrations,
CI-mode workspace tests, fresh-cache changed-crate Clippy, and warning-denied workspace Clippy pass.
Computer Use verified the rebuilt nine-of-nine Library with recording active. Existing media-root
and Windows capture lifecycle acceptance scenarios cover the native boundaries, so no duplicate
manual-only item was added.

## Checkpoint (2026-07-18): coalesced off-thread memory sampling

The combined audit's L-16 is fixed without changing the displayed metric. `MemorySampler` now owns
one async mutex and a one-second monotonic cache of either success or failure. The first stale caller
runs the exact private-resident process-tree walk on Tauri's blocking pool while concurrent callers
wait; they then reuse the completed result rather than duplicating the address-space scan.

`memory_status` is asynchronous and reads the managed sampler. The renderer keeps its two-second
visible cadence, skips invokes while the document is hidden, and refreshes immediately on
`visibilitychange` when shown again. Child-process enumeration, conhost exclusion, and private
working-set semantics are unchanged.

Plan commit `938b3ea`; implementation commit `fb30ca0`. Async fixtures prove eight concurrent calls
execute one measurement and that failures are cached then retried after expiry. The UI contract
requires the async managed sampler, blocking-pool boundary, hidden guard, and visibility refresh.
All 421 app unit tests, 77 UI contracts, CI-mode workspace tests, fresh app Clippy, and
warning-denied workspace Clippy pass. Computer Use verified a live RAM value, minimized the rebuilt
app for three seconds, restored it, and observed sampling resume with the nine-of-nine Library
healthy. No manual-only item remains.

## Checkpoint (2026-07-18): transition-only Cloud gallery rendering

The combined audit's L-32 is fixed. Cloud upload progress reconciliation is now DOM-free in
`CloudCore` and returns the normalized record plus a `renderRequired` decision. Byte-only multipart
ticks still update the deck percentage immediately, but they preserve the upload record timestamp
and do not rebuild either gallery or rearm poster observers.

The first record plus path, local/remote identity, URL, visibility, status, or error transitions
still render synchronously. That preserves Cloud membership, search/filter results, sort order,
visibility badges, processing/failure states, and terminal uploaded state. Explicit null values in
native events now authoritatively clear stale remote/error fields rather than being mistaken for an
omitted field.

Plan commit `1bd80ca`; implementation commit `255a8a6`. Boa tests cover byte-only reconciliation,
all meaningful transitions, and a 500-event burst that produces zero gallery renders and no
timestamp churn. A UI contract proves the constant-size percentage update precedes the single
conditional render, and JavaScript syntax checks pass. All 419 app unit tests, eight CloudCore tests,
77 UI contracts, CI-mode workspace tests, fresh app Clippy, and warning-denied workspace Clippy are
green. Computer Use verified the rebuilt nine-of-nine Local gallery and disconnected Cloud view.
The existing large real-account upload scenario now also checks gallery stability during progress.

## Checkpoint (2026-07-18): typed rate-limited capture diagnostics

The combined audit's L-31 is fixed. ToolHelp snapshot entries now call their fallback executable
value `image_name`, while `AudioProcessInfo.process_path` remains reserved for a queried full image
path. Internal image lookup names and fixtures preserve the existing case-insensitive basename/path
matching and process-tree grouping behavior without implying that ToolHelp supplied a path.

WASAPI discontinuities now emit a typed `CaptureDiagnostic` through a process-wide handler installed
by the desktop before capture can start. Clipline routes those events into its existing bounded log;
each capture source emits immediately, suppresses repeats for 30 seconds, then reports the number
suppressed. Gap fill and packet handling are unchanged. Activation-blob safety comments now name the
actual `CoTaskMemAlloc` plus `PROPVARIANT`/`PropVariantClear` ownership path. The audit's cited FFmpeg
print was already absent, and a production-source contract keeps it absent.

Plan commit `c40ac40`; implementation commit `e5c51c2`. Pure tests cover the limiter sequence,
suppressed counts, typed formatting, and handler delivery; repository contracts enforce snapshot
naming, comment accuracy, no production WASAPI/FFmpeg `eprintln!`, and early desktop handler
installation. All 193 capture tests plus integrations, all 419 app tests in the CI-mode workspace,
fresh capture/app Clippy, and warning-denied workspace Clippy pass. Computer Use verified the
rebuilt nine-of-nine Library, and the live log received structured discontinuity events. The
existing Windows capture lifecycle acceptance scenario remains sufficient; no duplicate manual
item was added.

## Checkpoint (2026-07-18): centralized Windows platform helpers

The combined audit's L-30 is fixed. Generic Credential Manager ownership, decoding, and
write/read/delete behavior now live behind one safe `CredentialStore`; Cloud and osu! keep only
their domain labels and transactional adapters. Successful Win32 calls that return a null
credential, malformed nonempty blobs, invalid UTF-8, and embedded-NUL target/user strings all fail
safely, while the single owned credential wrapper guarantees `CredFree` on every branch.

Shell opening, free-space queries, atomic file replacement, null-terminated UTF-16 conversion, and
Windows error conversion are likewise centralized under `src/windows/`. Settings, poster, and osu!
enrichment publication share the replacement helper; game-icon and shell paths share the UTF-16
boundary. Neutral wall-clock helpers now live in `util`, removing the app/service/osu!/media clock
copies without changing their signed or unsigned call-site types.

Plan commit `5f69751`; implementation commit `b26b88e`. Seven Windows helper tests cover credential
decoding/labels, UTF-16, shell result boundaries, and the existing elevation/instance wrappers; a
signed-time boundary and a recursive repository contract prevent the duplicated APIs and clocks
from returning. All 419 app tests, CI-mode workspace tests, fresh app Clippy, and warning-denied
workspace Clippy pass. Computer Use verified the rebuilt nine-of-nine Library and opened the local
osu! API setup guide in Chrome through the centralized shell helper. The existing real credential
transaction acceptance scenario remains sufficient, so no duplicate manual item was added.

## Checkpoint (2026-07-18): bounded runtime diagnostic logging

The combined audit's L-29 is fixed. The process-lifetime diagnostic handle is now a locked writer
that tracks its active byte count and rotates before the next line would cross 1 MiB. Rotation
flushes and closes the live Windows handle, replaces one bounded old generation, and reopens the
active file. An oversized pre-fix log is migrated by retaining only its newest bounded tail, and a
single UTF-8 message is truncated on a character boundary so it cannot defeat the cap.

Generic window diagnostics now discard high-frequency move and resize events while retaining
focus, destroy, DPI, drag/drop, theme, and explicit close behavior. The redundant per-line flush is
gone; `File` writes remain direct and rotation performs the required flush.

Plan commit `7607b11`; implementation commit `d95568f`. Five log fixtures cover repeated
multi-generation rotation, newest-line retention, UTF-8 truncation, and legacy-tail migration;
window-event fixtures cover noisy and retained variants. All 413 app tests, CI-mode workspace tests,
fresh app Clippy, and warning-denied workspace Clippy pass. Computer Use moved the rebuilt window:
the log gained only the expected focus loss/gain pair, no move/resize lines, and the nine-of-nine
Library remained healthy. No manual-only item remains.

## Checkpoint (2026-07-18): collision-safe Riot ID matching

The combined audit's L-26 is fixed. League player names now parse into a normalized game name and
an optional normalized full Riot ID. Event attribution requires the full identity when both the
event and local player include taglines, while retaining the name-only fallback when either Live
Client payload omits a usable tagline.

Player-summary lookup scans the entire participant list for an exact full Riot ID before considering
fallbacks. When a participant supplies a valid `riotId`, that identity also takes precedence over
its legacy untagged `summonerName`, so an earlier same-name player with a different tagline cannot
shadow the local player.

Plan commit `af0322a`; implementation commit `2c40f15`. New fixtures put the wrong same-name
participant first, vary case and separator whitespace, reject a foreign taglined event, and retain
untagged compatibility. All 30 League unit tests plus its HTTP, marker, and poll integration tests
pass; fresh crate Clippy, 409 app tests within the CI-mode workspace suite, and warning-denied
workspace Clippy are green. Computer Use verified the rebuilt nine-of-nine Library. No manual-only
item remains for these deterministic payload variants.

## Checkpoint (2026-07-18): explicit event clock-anchor validation

The combined audit's L-25 is fixed. `recording_offset_s` now uses
`Instant::checked_duration_since` and returns a typed `ClockSyncError` when an anchor was sampled
before recording start. Legitimate negative offsets for game events that occurred before recording
remain unchanged; only the invalid wall-clock relation is rejected.

The League poller validates its newly sampled anchor immediately after the game-clock request,
before fetching cumulative event data or advancing `EventTracker`. The neutral error maps to the
existing Live Client invalid-response boundary with a diagnostic, so future/backfill misuse fails
visibly without silently shifting or consuming markers.

Plan commit `ae25fa1`; implementation commit `a4d2ad7`. All 13 event tests pass, including the typed
earlier-anchor case. A League HTTP integration supplies a future recording start, observes the
diagnostic error, and proves the event endpoint receives zero requests; normal negative-offset and
continuity tests remain green. Both changed crates pass fresh warning-denied Clippy, followed by
CI-mode workspace tests and workspace Clippy. Computer Use verified the relinked nine-clip Library.
No manual-only item remains for this latent invariant.

## Checkpoint (2026-07-18): bounded direct-upload retry backoff

The combined audit's L-24 is fixed. Retryable direct object-storage PUT failures now wait between
attempts using 250 ms / 500 ms exponential steps plus deterministic per-upload, part, and attempt
jitter. `Retry-After` delta seconds and HTTP dates become a minimum delay, with all local/server
delays capped at 30 seconds for foreground failure reporting. Tokio timers keep task abort/future
drop cancellation immediate.

Malformed request construction and redirect configuration errors now fall back from the direct
provider immediately; timeout/connect/request/body failures remain retryable. Existing status
policy still refreshes expired 403 presigns and retries 408, 429, and 5xx responses, while provider
fallback and terminal missing-ETag behavior are unchanged.

Plan commit `9083940`; implementation commit `dd896dc`. Pure tests cover deterministic exponential
jitter, server minimums/capping, delta/date/expired/malformed `Retry-After`, and existing integration
tests prove expired presigns still make three spaced PUTs and provider failure still restarts through
proxy. After a fresh app-crate clean, all 409 app tests, CI-mode workspace tests, and warning-denied
workspace Clippy pass. Computer Use verified the rebuilt nine-clip Library. The existing real Cloud
upload acceptance scenario now includes throttled direct-upload timing; no duplicate item was added.

## Checkpoint (2026-07-18): live extracted plugin icons

The combined audit's L-22 is fixed. Parsed profiles and resolved immutable catalog presentation
remain `OnceLock`-cached, while each `list_game_plugins` command gets an owned snapshot and overlays
only extraction-backed icons from the current cache file. A missing file is therefore not memoized:
if detection extracts it later, the next catalog request observes it in the same process. Manifests
with either explicit `extracted` icon mode or no bundled icon share this behavior.

Game detection finishes synchronous icon extraction before emitting its active-game event. The
renderer now refreshes the catalog on that event, updating supported-game rows, rail/cards, and an
open plugin settings dialog without an app restart. File reading/base64 work stays at startup and
game-change command boundaries rather than render paths.

Plan commit `91b1ada`; implementation commit `ea11121`. A temporary cache test proves missing-then-
created icon visibility in one process; catalog tests preserve immutable-cache identity while
requiring independent dynamic snapshots, and the detection refresh has a UI contract. After a
fresh app-crate clean, all 407 app tests, CI-mode workspace tests, JavaScript syntax, and
warning-denied workspace Clippy pass. Computer Use verified the rebuilt nine-clip Library and both
bundled League of Legends/osu! icons in Supported games. No manual-only item remains.

## Checkpoint (2026-07-18): partial local Library scans

The combined audit's L-21 is fixed. Local Library enumeration now returns a typed result with
readable clips plus warnings. Failure to open or enumerate the configured media root remains fatal,
but an unreadable child entry/session is named, logged, skipped, and no longer hides clips from
readable sibling sessions. Sorting and exact-file asset authorization still run over every returned
clip.

The frontend applies a partial-scan warning only after the local request-generation gate accepts
that result, so an older slow refresh cannot overwrite newer Library state. A later complete scan
clears the prior Library warning only when it still owns the visible error text, preserving any
unrelated error that appeared afterward. Warning text is rendered through `textContent`.

Plan commit `252602e`; implementation commit `5e69249`. Deterministic tests inject an access-denied
child beside a readable session and verify the readable clip plus named warning, while a missing
root remains fatal. The warning ordering/clearing UI contract and changed JavaScript syntax checks
pass. After a fresh app-crate clean, all 406 app tests, CI-mode workspace tests, and warning-denied
workspace Clippy pass. Computer Use verified the rebuilt complete Library at nine of nine clips
without a warning. No manual-only item remains for this deterministic enumeration boundary.

## Checkpoint (2026-07-18): serialized microphone test sessions

The combined audit's L-20 is fixed. Microphone test state now owns a monotonic generation and stop
sender. Allocating a generation, stopping the previous session, and installing its replacement are
one locked transaction, so concurrent starts cannot overwrite the only control sender and strand a
worker holding the microphone. Workers stop on either an explicit message or channel disconnect,
and named thread creation is fallible with conditional state rollback.

Live monitor publication and error/stopped completion are serialized against generation
replacement. A superseded worker therefore cannot emit a late level/error event or clear the
newer active session. Explicit stop and replacement also remain ordered after any in-progress
event publication.

Plan commit `0765beb`; implementation commit `065c9a7`. Focused tests cover disconnected control
channels, 12 concurrent replacements with one surviving generation, and stale publish/finish
rejection. After a fresh app-crate clean, all 404 app tests, CI-mode workspace tests, and
warning-denied workspace Clippy pass. Computer Use verified the rebuilt nine-clip Library plus two
real default-microphone start/stop cycles; controls returned to idle and the process settled at 32
threads after stopping. No manual-only item remains for this lifecycle boundary.

## Checkpoint (2026-07-18): validated capture readback boundaries

The combined audit's L-19 is fixed. WASAPI buffers are now viewed only as alignment-one byte
slices and decoded with fixed-size little-endian copies, avoiding typed-slice alignment
assumptions for float32 and PCM16/24/32. Frame/sample/byte arithmetic is checked, truncated or
extra buffers are rejected, and non-silent null buffers fail safely. A packet guard pairs every
successful `GetBuffer` with exactly one `ReleaseBuffer`, including validation errors and unwinding.

NV12 readback validates nonzero even dimensions, row pitch, allocation sizes, plane offsets, and
the complete addressable mapped span before allocation or pointer arithmetic. Null mapped pointers
are rejected. The shared D3D read-map guard now guarantees exactly one `Unmap` on every return and
unwind path for both NV12 and BGRA staging reads.

Plan commit `efac254`; implementation commit `bd2d617`. Misaligned and malformed audio fixtures plus
NV12 dimension/pitch/overflow layout tests pass. Capture has 193 unit, four end-to-end, and one
FFmpeg roundtrip test green; CI-mode workspace tests and warning-denied workspace Clippy also pass
after a fresh capture-crate clean. The current adapter lacks a video processor, so the real NV12
converter device test self-skipped; the existing Windows capture lifecycle acceptance scenario
covers the hardware path and no additional manual-only item is needed.

## Checkpoint (2026-07-18): narrow renderer authority

The combined audit's L-17, L-18, and L-33 are fixed. The renderer no longer sends an external URL
to the native shell. It sends only `remote_clip_id`; native code validates the same conservative ID
alphabet used for Cloud assets, constructs one encoded path segment from the saved public/host URL,
and launches that configured origin. Private deployments and a distinct public frontend remain
supported without granting arbitrary renderer-selected navigation.

Marker presentation now uses shared own-property lookup, so inherited keys such as `constructor`
and `__proto__` cannot become kinds/categories/icons. CSS marker art accepts only a simple bundled
`assets/markers/*.png` path or canonical PNG data URL; invalid art falls back to the existing SVG
glyph. Gallery/review call the same DOM-free helper. The main-window capability now retains only
core defaults, toggle-maximize, close, drag, and the three used autostart operations; direct
minimize remains a native command, while direct maximize/unmaximize/resize grants are gone.

Plan commit `b80fff3`; implementation commit `bdff7aa`. Focused native/player/UI contracts passed,
including inherited-object and CSS-delimiter fixtures. After a fresh app-crate clean, all CI-mode
workspace tests and warning-denied workspace Clippy passed (401 app, 87 player-core, 76 UI-contract
tests). Computer Use verified the rebuilt nine-clip Library and exercised maximize/restore,
minimize/reopen, titlebar dragging, close-to-tray, and single-instance restoration. The app remains
open for testing. Only a real-account Cloud page-origin check remains on the final manual list.

## Checkpoint (2026-07-18): verified FFmpeg release staging

The combined audit's L-13 is fixed. Release staging no longer accepts an arbitrary directory or
copies its contents wholesale. `ffmpeg-runtime.json` pins BtbN's retained
`autobuild-2026-06-30-13-34` x64 LGPL-shared FFmpeg archive, archive digest, exact version and
license-safe configuration, upstream source/build links, and the size/hash of each allowed runtime
file. The selected version3 build excludes GPL/nonfree mode plus libx264/libx265.

`stage-ffmpeg-resource.ps1` hashes the regular archive before opening it, selects only the nine
manifest entries, verifies each extracted file, executes only the verified `ffmpeg.exe` for the
version/configuration probe, and builds the complete resource in an owned temporary directory. It
then atomically replaces staging and emits deterministic `PROVENANCE.json` beside the retained
license and independently replaceable FFmpeg runtime. Release instructions and third-party notices
now document immutable rotation, exact source/build provenance, and LGPL replacement rights.

Plan commit `87c3e32`; implementation commit `2890d0a`. The focused repository contract passed.
A tiny archive with the exact expected name was rejected on SHA-256 before ZIP access. Real staging
removed an injected `evil.dll`, produced exactly 11 resource files, and matched every declared
size/hash plus the receipt. After a fresh app-crate clean, all CI-mode workspace tests and
warning-denied workspace Clippy passed. This batch changes release inputs only, so no native app
rebuild was required. The final acceptance list now includes inspecting both installed variants and
exercising their packaged FFmpeg runtime.

## Checkpoint (2026-07-18): owned dependency and fixed-runtime maintenance

The combined audit's L-12 is fixed. The abandoned `audiopus`/`audiopus_sys` pair is gone. Capture,
MP4 mixing/remux, and app fixtures now share `shiguredo_opus` 2026.1.0 with libopus 1.6.1. Clipline
carries a narrow Apache-2.0 controlled fork because that release publishes `opus.lib` for Windows
while its build script expects `libopus.a`. The fork chooses the correct platform filename and
embeds the reviewed Windows plus Ubuntu 22.04/24.04 artifact hashes; it refuses unknown targets or
changed artifacts. Provenance, exact patches, owner, review deadline, and removal conditions are
recorded beside the fork and in `docs/dependency-policy.json`.

The two `reqwest` release lines cannot safely converge in this repository today: Clipline and the
pinned cloud API use 0.12, while `tauri-plugin-updater` owns 0.13. The exact split is now a quarterly
expiring exception with an upstream convergence trigger. Moving one first-party caller alone would
retain both stacks; downgrading the updater would discard current fixes.

The standalone WebView2 runtime now has a machine-readable version/review manifest and a release
preflight. The script rejects manifest/Tauri path drift, review windows beyond 30 days, overdue
reviews, and a missing staged `msedgewebview2.exe`. The repository contract also expires the review
automatically in CI. Every standalone release must review the official Fixed Version release and
regress H.264/Opus playback plus HEVC/AV1 capability detection.

Plan commit `c6aae09`; implementation commit `706d329`. The fresh build passed 401 app tests, 190
capture tests, 109 MP4 tests, all remaining workspace tests, and warning-denied workspace Clippy.
RustSec reports zero vulnerabilities and 18 informational unmaintained warnings, down from 19.
Computer Use verified the rebuilt nine-clip Library and active H.264/Opus playback advancing from
0:00 to 0:09. The final acceptance list contains the standalone installer/runtime/update test that
requires release staging; existing real capture/export tests cover the new Opus codec boundary.

## Checkpoint (2026-07-18): reproducible dependency security gates

The combined audit's L-11 is fixed. `anyhow` is locked to 1.0.103, clearing
RUSTSEC-2026-0190. Running the newly added RustSec gate also surfaced newer actionable advisories,
so `quinn-proto` is now 0.11.15 and the XML chain is on `quick-xml` 0.41 through `plist` 1.10.
Because released `wayland-scanner` 0.31.10 still pins vulnerable quick-xml 0.39, Cargo temporarily
patches only that build-time crate to the exact upstream commit that already adopted 0.41; there is
no advisory ignore.

All remote workflow actions are pinned to full reviewed commits with version/channel comments,
checkout credentials are not persisted, and workflow tokens are least-privilege. A separate
dependency-security workflow runs RustSec on dependency changes, weekly, and on demand. The checked
in audit policy keeps ignores empty and documents the owner/rationale/expiry/removal requirements
for any future exception. Dependabot proposes weekly Cargo and GitHub Actions updates.

Plan commit `d2b1492`; implementation commit `a1b3e20`. A repository-security integration contract
pins the fixed crate floors, SHA-only remote actions, readable pin comments, RustSec presence,
empty-ignore policy, and both Dependabot ecosystems. The local cargo-audit 0.22.2 scan reports zero
vulnerabilities; its 19 informational unmaintained warnings feed directly into L-12. Fresh-cache app
Clippy, CI-mode workspace tests (401 app tests plus the repository contract), and workspace Clippy
pass with warnings denied. No native or manual-only acceptance item is needed for this CI/lockfile
batch.

## Checkpoint (2026-07-18): pinned League loopback transport

The combined audit's L-10 is fixed. League Live Client bases are now parsed once and accepted only
as plain HTTP(S) root URLs with no credentials, query, or fragment. Numeric IPv4/IPv6 loopback
addresses are retained, while `localhost` is rewritten to `127.0.0.1` before request construction,
so DNS and hosts-file changes cannot move the connection off loopback.

The dedicated reqwest client disables redirects and all configured proxies before enabling invalid
certificates for Riot's self-signed local endpoint. Fixed Live Client paths are joined against the
normalized URL instead of concatenated renderer/configuration text. The existing one-second connect,
two-second request/read, and 4 MiB response bounds remain intact.

Plan commit `783482b`; implementation commit `a49813e`. The League crate has 28 unit tests plus five
integration tests. New coverage pins IPv4/IPv6/localhost normalization, rejects remote hosts and URL
tricks, structurally requires proxy/redirect disabling, and proves a redirect target receives zero
requests. Fresh-cache League Clippy, CI-mode workspace tests (401 app tests), and workspace Clippy
pass with warnings denied. Computer Use verified rebuilt app startup and the nine-clip Library. The
existing real-match/network-interruption acceptance scenario covers endpoint continuity.

## Checkpoint (2026-07-18): backend-owned filesystem authority

The combined audit's L-09 is fixed. Changing the media root now requires an exact, transient
authorization issued by the native folder picker; renderer text alone cannot grant a new root.
The picker starts from the persisted backend setting rather than a renderer-provided path, and
validation rejects filesystem/drive roots plus the Windows profile, Windows, ProgramData, and
Program Files roots. Authorization remains retryable after an unrelated save failure and is
consumed only after the settings/runtime/storage transaction commits.

The asset protocol no longer has static or runtime recursive directory grants. Library MP4s,
generated poster JPEGs, Cloud cache files, and audio previews are canonicalized, containment- and
extension-checked, then granted one exact file at a time. Custom-game icon extraction now accepts a
process id, re-enumerates running windows in the backend, and only passes an existing canonical
local `.exe` to Windows Shell APIs; renderer paths, UNC paths, and device paths are rejected.

Plan commit `03a8776`; implementation commit `f80117b`. The app suite has 401 tests and 74 UI
contracts, including native-folder authorization, sensitive-root rejection, local executable path
validation, and exact-scope ownership. Fresh-cache app Clippy, CI-mode workspace tests, and
workspace Clippy pass with warnings denied. Computer Use verified all nine local posters, live clip
playback, the backend-rooted native folder picker with cancellation, and backend-enumerated custom
game windows without modifying settings or media.

## Checkpoint (2026-07-18): explicit origin-bound plain HTTP consent

The combined audit's L-08 is fixed. Entering a plain-HTTP Clipline Cloud URL now reveals an
explicit checkbox that names the normalized origin receiving the password. The renderer no longer
derives `plain_http_confirmed` from the URL scheme. It blocks `cloud_connect` before invocation
unless the checkbox is checked and its stored origin exactly matches the active normalized origin;
HTTPS requests continue with the flag false.

The acknowledgment is transient and resets when the scheme, host, or effective port changes.
Path-only edits on the same origin retain it. Programmatic host replacement is also safe because
the request-time comparison rejects stale consent even before input-event synchronization. Backend
validation remains authoritative for the limited loopback/private HTTP hosts Clipline permits.

Plan commit `036c882`; implementation commit `962ba5e`. Five pure CloudCore tests cover checked,
unchecked, wrong-origin, wrong-port, and empty consent states, while 73 UI contracts pin the
pre-request guard, explicit control, origin reset, backend flag, and bounded layout. Fresh-cache
app Clippy, CI-mode workspace tests (398 app tests), and workspace Clippy pass with warnings denied.
Computer Use verified the normalized warning and visible checkbox, a blocked unconfirmed connect,
port-change invalidation after consent, and clean wrapping for a long URL. No manual-only item
remains for this finding.

## Checkpoint (2026-07-18): cloud auth preserves unsaved settings

The combined audit's L-07 is fixed. Connect and disconnect now snapshot the complete settings form
before their first await. After authentication changes, a pure CloudCore merge patches only the
backend-owned host/public URL, connected identity, credential target, and upload-record fields into
`currentSettings`, `settingsDraft`, and the dirty-comparison baseline. It no longer calls the full
`fillSettings` repaint that replaced unrelated draft values and controls.

Recording, audio, storage, game, and general edits survive unchanged. User-editable Cloud defaults
and delete-local policy also remain the draft values until Save Settings, while authoritative
account and upload state immediately drives the profile, gallery, and connection UI. Account-key
changes still invalidate cloud request generations and cached listings.

Plan commit `d3c90a9`; implementation commit `4ad75ac`. A pure merge fixture covers unrelated
settings, Cloud preferences, identity, credentials, public URL, cloned upload records, and account
replacement; the 73 UI contracts pin pre-await snapshots and prohibit full settings repaint during
auth refresh. Fresh-cache app Clippy, CI-mode workspace tests, and workspace Clippy pass with
warnings denied. Computer Use verified the rebuilt Cloud settings pane and clean return to the
nine-clip Library. The existing real-account credential acceptance scenario now also checks draft
preservation across reconnect/disconnect.

## Checkpoint (2026-07-18): isolated concurrent poster generation

The combined audit's L-06 is fixed. Every FFmpeg poster attempt now reserves a distinct sibling
temp file with `create_new` and a process/counter identity. An RAII owner removes exactly that file
on spawn failure, encode failure, publish failure, or early return, so overlapping attempts cannot
delete or overwrite one another and no in-flight-key map can grow over time.

Only a successful FFmpeg exit reaches publication. Windows uses `MoveFileExW` with replace-existing
and write-through flags to atomically replace a stale cached poster; other platforms use the native
rename boundary. The visible poster is therefore always either the previous complete JPEG or one
new complete JPEG, even when two requests finish together. This also corrects stale-poster refresh
on Windows, where plain `std::fs::rename` could not replace an existing destination.

Plan commit `9440a95`; implementation commit `509e5cd`. The app suite now has 398 unit tests,
including independent concurrent reservations, owner-scoped cleanup, and real Windows atomic stale
replacement. Fresh-cache app Clippy, CI-mode workspace tests, and workspace Clippy pass with warnings
denied. Computer Use verified normal startup and complete cached thumbnails across the nine-clip
Library. No manual-only item remains for this filesystem concurrency boundary.

## Checkpoint (2026-07-18): validated multipart upload work lists

The combined audit's L-05 is fixed. Before either authenticated proxy upload or direct object-store
upload reads a chunk, one shared validator now checks the server's complete missing-parts list. Part
size must be positive and within the 64 MiB client bound, the file-derived part count must fit the
protocol, and every part number must be nonzero, unique, and within the file-derived range. Valid
resumable subsets retain their server-provided order. The file reader keeps its per-part checks as a
second defensive boundary.

The H-05 file-streaming batch had already replaced `saturating_sub(1)` and rejected part zero at the
reader. This batch closes the remaining list-level gap, preventing duplicate chunks from being sent
and acknowledged twice and preventing malformed work from reaching either network transport.

Plan commit `6ba62d0`; implementation commit `b353966`. The app suite now has 396 unit tests; new
fixtures cover zero, duplicate, out-of-range, empty, reordered valid, proxy, and direct work lists.
Fresh-cache app Clippy, CI-mode workspace tests, and workspace Clippy pass with warnings denied.
Computer Use verified normal startup and the nine-clip Library. No manual-only item remains for this
malformed-protocol boundary.

## Checkpoint (2026-07-18): unified keyboard contracts

The combined audit's L-03 is fixed. Settings parsing now produces one crate-private typed hotkey
specification containing modifier state and a distinct function-key, keyboard-key, or mouse-button
value. The Windows low-level hook maps that specification directly to virtual keys instead of
reparsing the normalized display string, so literal `Ctrl+Shift+F` can no longer be mistaken for a
malformed function key while `F1` through `F24` and mouse buttons retain their existing mappings.

The orphaned review-player `KeyF` intent was removed because focus mode and its UI had already been
removed; the browser event is no longer prevented for an action the dispatcher cannot perform. The
global player shortcut guard now derives modal ownership from `document.querySelector("dialog[open]")`
instead of an incomplete dialog-id list, automatically covering detected-games, window-picker,
rename-file, and future native dialogs while preserving the separate Settings and form guards.

Plan commit `94ab793`; implementation commit `cc836fa`. The app suite now has 394 unit tests, 86
player-core tests, and 72 UI contracts, including literal/function/mouse virtual-key identity,
released `KeyF`, and data-driven modal ownership. Fresh-cache app Clippy, CI-mode workspace tests,
and workspace Clippy pass with warnings denied. Computer Use verified normal startup, the Hotkeys
settings pane with both binding fields, and clean close back to the nine-clip Library. No new
manual-only item remains for this deterministic contract.

## Checkpoint (2026-07-18): exact Windows native-resource ownership

The combined audit's L-01 is fixed. WASAPI mix formats now carry an explicit borrowed-stack or
owned-COM allocation variant. Only the `GetMixFormat` variant calls `CoTaskMemFree`, and RAII frees
it on unsupported-format, initialization, service, start, and success paths. The fixed process
loopback format can no longer reach a stack-pointer free. The finding's unused event-handle branch
had already disappeared with M-14's pull-mode process loopback conversion and was verified absent.

Media Foundation `ProcessOutput` now writes into an owned guard whose `pSample` and `pEvents` fields
release on every success, stream-change, missing-sample, and arbitrary error branch. Taking a sample
atomically replaces its owner slot with `None`, so packet conversion errors release the moved sample
normally while the guard releases only remaining fields.

Plan commit `b3ffca4`; implementation commit `3c5d059`. The capture suite now has 190 unit tests,
including borrowed/COM wave-format ownership and drop-spy coverage for taken, cleared, and untouched
`ManuallyDrop` values. Fresh-cache capture Clippy, CI-mode workspace tests (393 app tests), and
workspace Clippy pass with warnings denied. Computer Use verified normal startup and the nine-clip
Library. No new manual-only item remains beyond the existing Windows capture lifecycle scenario.

## Checkpoint (2026-07-18): enforced shared D3D11 synchronization

The combined audit's M-23 is fixed. The Windows D3D wrapper now has one idempotent guard that casts
to `ID3D10Multithread`, enables protection when absent, and verifies the device reports protection
before returning. Clipline-created hardware and WARP devices use that same guard instead of a
separate unchecked setter.

Every safe boundary that accepts and then shares a caller-provided D3D11 device now establishes the
invariant before immediate-context work: WGC and DXGI capture construction, D3D video-processor
conversion, NV12/BGRA readback, GPU and CPU FFmpeg encoder construction, and the D3D-aware Media
Foundation encoder. Query/enable failures propagate through the existing capture, Windows, or
encoder error type instead of proceeding with an undocumented concurrency precondition.

Plan commit `fe22cca`; implementation commit `fe55590`. The capture suite now has 187 unit tests.
A WARP test starts from deliberately disabled protection and covers enable/idempotence; the public
BGRA readback test proves that boundary repairs the same device. On the real interactive desktop,
the caller-provided WGC constructor also restored deliberately disabled protection and captured a
frame. Fresh-cache capture Clippy, CI-mode workspace tests (393 app tests), and workspace Clippy pass
with warnings denied. Computer Use verified normal startup with all nine clips visible. No new
manual-only item remains beyond the existing Windows capture lifecycle acceptance scenario.

## Checkpoint (2026-07-18): generation-safe local Library refreshes

The combined audit's M-22 is fixed. Every local `list_clips` request now owns a monotonically newer
generation and may mutate `clipsCache`, the active review, or the gallery only while it remains the
latest request. Superseded successes and failures are ignored. Successful rename, delete, and export
mutations explicitly invalidate snapshots that began before their optimistic cache update, so an
older filesystem view cannot undo the mutation or close a newly updated review.

Saved and osu! enrichment events now use one fire-and-forget refresh wrapper that catches current
failures and reports them through the existing visible error surface. Awaited settings, upload, and
startup refreshes retain their existing propagation, while local/cloud source switching and the
separate cloud account-scoped request gate are unchanged.

Plan commit `1f05190`; implementation commit `9cebaf5`. The 71 UI contracts pin generation checks,
pre-mutation invalidation, and caught event refreshes; the existing request-gate unit tests cover
supersession and invalidation behavior. JavaScript syntax checks, fresh-cache app Clippy, CI-mode
workspace tests (393 app tests), and workspace Clippy pass with warnings denied. Computer Use
verified the nine-clip Library and opening a clip into review. No manual-only acceptance item remains
for this deterministic race.

## Checkpoint (2026-07-18): verified writable media-root fallback

The combined audit's M-21 is fixed. Recording now verifies a configured media directory by
atomically reserving a unique probe file, writing and syncing one byte, and removing the probe.
An existing but unwritable, disconnected, full, or otherwise unusable root therefore falls back to
the default `Videos\Clipline` directory instead of passing `create_dir_all` and failing later. The
fallback receives the same probe, and a double failure reports both paths and causes.

The recorder publishes its actual resolved root before normal status events. Shared Library state
and the WebView asset scope follow that root, so fallback clips appear and play immediately instead
of leaving the UI pointed at the unavailable configured folder. Settings saves apply the same
writable preflight before committing runtime or persisted changes. Routine Library reads do not
repeat the durable probe, avoiding a disk/network sync on every refresh.

Plan commit `4fe2d31`; implementation commit `410a7da`. The app suite now has 393 unit tests and 70
UI contracts, including injected existing-directory ACL denial, fallback failure diagnostics,
probe cleanup, and resolved-root state/scope propagation. Fresh-cache app Clippy, CI-mode workspace
tests, and workspace Clippy pass with warnings denied. Computer Use verified normal startup with all
nine clips visible and the Settings UI opening. A real unwritable/removable-volume scenario remains
on the final manual acceptance list.

## Checkpoint (2026-07-18): scoped built-in and custom game identities

The combined audit's M-20 is fixed. Built-in IDs now live in one reserved catalog and runtime game
identity is explicitly `BuiltInPlugin` or `Custom`; detection, event-source selection, osu! title
tracking, active-rule continuity, session metadata, and the osu! minimum-duration policy no longer
infer privileges from an unscoped string. A custom identity cannot become a plugin even if an
adversarial test gives it the text `osu` or `league_of_legends`.

Persisted custom IDs must use a bounded canonical `custom-` slug namespace. Settings normalization
deterministically migrates built-in collisions, empty IDs, and legacy/malformed IDs to unique
`custom-migrated-…` values before they reach runtime. Each migrated record retains a bounded legacy
ID alias alongside its name and embedded icon. Historical session metadata resolves that exact
alias plus name to the custom icon and is explicitly excluded from built-in plugin presentation.
New frontend IDs reserve the live built-in catalog as an additional defense.

Plan commit `0e07f88`; implementation commit `2d0a33f`. The app suite now has 390 unit tests and 69
UI contracts, including deterministic collision migration/idempotence, namespace validation,
custom-impostor event/title/duration isolation, and historical icon routing. Fresh-cache app
Clippy, CI-mode workspace tests, and workspace Clippy pass with warnings denied. Computer Use
verified the nine-clip library and Settings > Games with League of Legends and osu! isolated from
the empty custom-game list. No manual-only acceptance item remains for this finding.

## Checkpoint (2026-07-18): owned and retryable Windows file clipboard

The combined audit's M-18 is fixed. Clipboard file-copy commands now derive a real native owner
from the invoking Clipline webview window, retry a busy clipboard for a short bounded interval,
and call `EmptyClipboard` before publishing `CF_HDROP`. The movable allocation transfers to
Windows only after `SetClipboardData` succeeds; every failure path closes an opened clipboard and
frees the allocation exactly once.

Plan commit `b941c91`; implementation commit `68bbc82`. A deterministic transaction test covers
busy retries, exact open/wait/empty/set/close order, empty/set failures, and never closing a
clipboard that was not opened. The UI contract pins native-window injection and ownership setup.
Fresh-cache app Clippy, CI-mode workspace tests (386 app tests), and workspace Clippy pass with
warnings denied. Computer Use exercised Copy Clip from the real review UI and PowerShell verified
one existing `.mp4` in Windows' file-drop clipboard. Brief and persistent contention remain on the
final manual acceptance list because they require another desktop clipboard owner.

## Checkpoint (2026-07-18): lossless MP4 track timing and codec arrays

The combined audit's M-17 is fixed, along with the pending L-02/L-27/L-28 overlaps. The hybrid
writer now accepts checked absolute per-track decode times, emits those times in fragmented
`tfdt` boxes, and records presentation runs separately from contiguous media samples. Finalized
files use versioned edit lists for leading and internal silence/blank spans; the 720 kHz movie
clock exactly represents Clipline's 90 kHz video and 48 kHz Opus clocks. Track and movie durations
cover the real presentation end while `mdhd` continues to describe encoded media duration.

Finalized-file parsing maps supported version-0/1 edit lists back to integer presentation ticks and
rejects rate-adjusted, negative, overlapping, backward, or mid-sample edits. Trim snaps and selects
on integer/rational boundaries, rebases each retained track to the aligned video origin, and keeps
later gaps. All in-memory, file-backed, selected-audio, and mixed-audio remux paths write contiguous
runs at their original times. Replay segments now retain each audio track's first packet PTS in RAM
and disk storage; replay and full-session output use those stamps, including audio-empty GOPs and
later discontinuities. Cumulative endpoint quantization prevents per-frame rounding drift.

H.264 and HEVC configs now retain every SPS/PPS/VPS entry through `avcC`/`hvcC` parse, trim, and
remux while singleton encoder constructors stay ergonomic. Writer configuration is validated before
output mutation, scalar reads cannot borrow bytes from sibling boxes, reserved eight-layer HEVC
metadata is rejected, and malformed public sample metadata returns `InvalidData` instead of
panicking.

Plan commit `d694c69`; implementation commit `ec6f373`. Focused results: 109 MP4 tests, 17 buffer
tests, and 186 capture tests. CI-mode workspace tests (385 app tests) and fresh/workspace Clippy pass
with warnings denied. Deterministic fixtures cover delayed onset, an empty audio GOP, an internal
gap, replay/full-session edit lists, integer trim rebasing, malformed edits, complete multi-parameter
arrays, and Opus pre-skip continuity. One real playback acceptance item was added for delayed/gapped
audio export.

## Checkpoint (2026-07-18): bounded FFmpeg subprocess lifecycle

The combined audit's M-15 is fixed. Probe commands now start a named stdout reader immediately,
retain at most 4 MiB, and continue draining excess bytes through EOF while the parent polls the
child. One shared deadline primitive returns a real exit status or kills and reaps on timeout;
`try_wait` errors also trigger best-effort kill/reap cleanup. Probe spawn/reader setup failures no
longer leave a live child behind.

Encoder finish closes stdin, lets the existing stdout reader drain concurrently while FFmpeg gets
a documented 30-second flush grace, and waits for the process before joining the reader. A timeout
kills/reaps first, then joins/drains and reports that the encoded tail was discarded. `Drop` uses
the same finite cleanup and recognizes an encoder already cleaned by `finish`. Normal exit still
preserves tail packets and then applies reader, exit-status, and input/output-count validation.

Plan commit `75acdf6`; implementation commit `8ff611e`. The 185 capture unit tests include an
8 MiB probe burst retained at a 1 MiB test cap, bounded-reader exhaustion, wedged probe kill/reap,
wedged encoder kill-before-join, and a normal two-picture encoded tail. Fresh-cache capture Clippy,
CI-mode workspace tests (385 app tests), and workspace Clippy pass with warnings denied. The real
FFmpeg/mux integration self-skipped because no FFmpeg binary was discoverable on this machine.
Computer Use verified normal startup with all nine clips at 6.2 MB. No manual-only acceptance item
remains for the deterministic process lifecycle.

## Checkpoint (2026-07-18): Windows capture lifecycle contracts

The combined audit's M-14 is fixed. Per-process WASAPI loopback no longer requests event-callback
mode and then ignores the registered event. It now uses the supported shared pull model with
loopback/autoconversion flags and a one-second device buffer, matching Clipline's endpoint polling
headroom. The existing recorder cadence drains it every video step, including duplicate frames for
an idle WGC source. Unused event creation, registration, handle storage, and teardown are removed.

WGC now registers `GraphicsCaptureItem.Closed` and retains both the `Closed` and `FrameArrived`
tokens. Target closure atomically marks the bounded queue closed, discards queued stale textures,
wakes a blocked receiver, and rejects later frame callbacks even though their sender clones remain
alive. The handlers are revoked during teardown. `next_frame_timeout` reports the closed channel as
end-of-stream, which `CadencedCapture` propagates instead of manufacturing another frozen frame.

Plan commit `4a8112e`; implementation commit `e3190a0`. The 178 capture tests include pull-mode
configuration, a real process-loopback start/poll/drop smoke, explicit queue close with retained
callback senders, and blocked-receiver wakeup; the app suite adds cadence closure propagation for
385 tests. Fresh-cache capture/app Clippy, CI-mode workspace tests, and workspace Clippy pass with
warnings denied. Computer Use verified normal startup with all nine clips at 6.4 MB. Continuous
real process audio during a static image and closing a live captured window are on the final manual
acceptance list because they require actual Windows audio and capture-item events.

## Checkpoint (2026-07-18): bounded pending audio and clock discontinuities

The combined audit's M-13 is fixed. The recorder now reserves encoded payload bytes for every
pending audio track as well as the current video GOP and any pre-keyframe video. Lead-in removal
and each segment seal recalculate the retained audio reservation, so old tracks do not accumulate
against later GOPs. The shared pending ceiling remains the smaller of the replay budget and 64 MiB.
A broken encoder that fails to close a GOP for ten seconds now stops with an explicit keyframe/GOP
duration error even when its encoded payload remains small.

Large positive WASAPI timestamp gaps still allocate at most five seconds of silence, but the PCM
assembler now records a monotonic timeline anchor at the absolute stereo-pair boundary where the
source resumes. The bounded silence is shortened by at most one 20 ms frame to end on an Opus
packet boundary. The first resumed packet lands on the new source timestamp and subsequent packets
continue at 20 ms cadence instead of remaining permanently behind by the discarded clock gap.

Plan commit `d2e6517`; implementation commit `05152fd`. The 174 capture unit tests include
combined audio/video pressure, per-GOP reservation release, duration failure, one-hour clock jumps,
post-jump cadence, and a discontinuity after partial PCM. Fresh-cache capture Clippy, CI-mode
workspace tests (384 app tests), and workspace Clippy pass with warnings denied. Computer Use
verified normal startup with all nine clips at 6.4 MB. No manual-only acceptance item remains for
these deterministic resource and timeline state machines.

## Checkpoint (2026-07-18): bitstream-authored picture and sync boundaries

The combined audit's M-12 is fixed. H.264 and HEVC Annex-B framing now uses access-unit
delimiters plus the codecs' first-slice fields, so every standards-valid multi-slice picture stays
one MP4 sample. Parameter-set and SEI prefix NALs after a completed picture are held for the next
picture. The streaming classifier still works when any start code or slice header is divided
across stdout reads.

AV1 sync status now comes from the frame/frame-header OBU rather than configured GOP position;
reduced still-picture streams and `show_existing_frame` are handled explicitly, while malformed
or metadata-free temporal units fail the encoder. FFmpeg output consumes exactly one queued input
timestamp per encoded picture. Extra output and missing output at finish are encoder errors rather
than causes to synthesize timestamps and silently desynchronize a replay.

Plan commit `a8b92a9`; implementation commit `68c6606`. The 170 capture unit tests include new
multi-slice H.264/HEVC, AV1 frame-type, malformed-metadata, and timestamp-cardinality regressions.
The FFmpeg/mux integration now asserts exactly one packet per input frame, though it self-skipped
on this machine because FFmpeg was not on `PATH`. Fresh-cache capture Clippy, CI-mode workspace
tests (384 app tests), and workspace Clippy pass with warnings denied. Computer Use verified normal
startup with all nine clips at 6.5 MB. No manual-only acceptance item remains for the deterministic
bitstream rules; supported real encoder fixtures remain covered whenever the integration binary is
available.

## Checkpoint (2026-07-18): bounded incremental Annex-B framing

The combined audit's M-11 is fixed. `AnnexBFramer` no longer allocates a complete start-code list
or rescans its accumulated buffer on every FFmpeg stdout chunk. It retains one incremental scan
cursor, the current access-unit start, and the most recent incomplete NAL boundary. A NAL is
classified exactly once when the following start code arrives, and all offsets are adjusted when
emitted prefixes are drained.

The 32 MiB ceiling is checked with overflow-safe `current + incoming` arithmetic before extending
the buffer, including the no-start-code path that previously returned before its guard. Exceeding
the limit clears the entire framing generation and every cursor/boundary field; no suffix is kept,
so discarded zero bytes cannot combine with a future chunk into a synthetic delimiter. Valid
three- and four-byte start codes remain recognized across every reader split point.

Plan commit `1f8d1f4`; implementation commit `725a310`. All eight framing tests pass, including
incremental delimiter-free scanning, cap/reset, every four-byte-code split, and post-reset
non-merging. Fresh-cache capture Clippy, CI-mode workspace tests (384 app tests), and workspace
Clippy pass with warnings denied. Computer Use verified normal startup with all nine clips at
6.4 MB. No manual-only acceptance test remains for this pure byte-stream boundary.

## Checkpoint (2026-07-18): durable single-flight osu! enrichment

The combined audit's M-09 is fixed. Startup, library refresh, connection tests, and completed-save
triggers now acquire a process-wide lease keyed by the canonical configured media root. An
overlapping pass for that root coalesces instead of issuing duplicate API requests or racing queue
files; other roots remain independent and RAII releases the lease on every return/error path. The
save trigger now uses the configured root rather than treating its session folder as another key.

Persisted queue state now schedules work. New jobs run immediately; pending attempts back off from
one minute to a six-hour cap, and `Failed` legacy jobs re-enter after a six-hour delay capped at one
day. A pass fetches only for due jobs, and a failed shared API fetch atomically increments those
jobs so repeated refreshes cannot hammer the service. Malformed, unreadable, mismatched, or missing
jobs are logged and moved to unique `.invalid.<pid>.<counter>` siblings individually; valid jobs in
the same directory continue and quarantine files are never rediscovered.

All pending/retry/failed/marker JSON now publishes through unique create-new sibling temporaries,
file sync, and replace-existing/write-through rename. Owned temporaries clean themselves on every
failure, eliminating partial JSON and breaking any swapped link at publication rather than writing
through it.

Plan commit `0b72632`; implementation commit `16b20f1`. Eighteen focused enrichment tests plus
worker-lease and no-credential tests cover coalescing, independent roots, retry caps, failed-record
re-entry, atomic replacement, mixed malformed/valid discovery, and quarantine. Fresh-cache app
Clippy, CI-mode workspace tests (384 app tests), and workspace Clippy pass with warnings denied.
Computer Use verified normal startup with all nine clips at 6.4 MB. No manual-only acceptance test
remains for these deterministic worker and persistence guarantees.

## Checkpoint (2026-07-18): osu! enrichment filesystem boundary

The combined audit's M-08 is fixed. Discovery no longer returns bare deserialized enrichment
records whose embedded `clip_path` controls later I/O. It returns a path-bound job: the pending
sidecar is the actual regular file found under the canonical media root, and the MP4 is derived
from that sidecar's filename and directory. The serialized path remains only a schema-v1
consistency check and must canonicalize to that exact MP4.

Discovery accepts only an existing regular `.mp4` at the media root or one session directory
below it. It rejects mismatched/missing targets, sidecar or media reparse points, and linked session
directories. Marker publication, retry/failure rewrites, and completion deletion use only the
private bound paths, so crafted JSON cannot redirect a write or deletion. Clipline's existing
rename transaction continues rewriting the compatibility field when it moves a pending clip.

Plan commit `d1fdbf6`; implementation commit `d143dbc`. Fifteen focused enrichment tests cover
outside-path injection, missing MP4s, linked directories, safe retry targeting, discovery, and
score mapping. Fresh-cache app Clippy, CI-mode workspace tests (380 app tests), and workspace
Clippy pass with warnings denied. Computer Use verified normal startup with all nine clips at
6.5 MB. No manual-only acceptance test remains for this deterministic path boundary.

## Checkpoint (2026-07-18): League poller match continuity

The combined audit's M-07 is fixed. The League poller now owns one `EventTracker` for its whole
lifetime, so a failed Live Client request cannot discard the cumulative-event watermark. Each
successful batch compares both Riot's maximum event ID and game clock with the prior successful
batch. A rollback resets the watermark and emits the old-match/new-match boundary before the new
match's first event; small clock corrections do not reset it.

Polling failures receive bounded exponential backoff and a six-consecutive-failure grace window.
A brief outage emits no boundary, while sustained absence ends an active match once. `GameEnd`
still closes immediately, and an endpoint that lingers on its completed cumulative payload cannot
start a duplicate session. Tracker identity survives sustained absence, while the local player is
re-acquired when the endpoint returns. Heartbeats during unavailable-game waits and retry sleeps
make a dropped recorder receiver terminate the otherwise idle poller thread.

Plan commit `4af92c3`; implementation commit `905d976`. Six deterministic app lifecycle tests,
25 League unit tests, and five League HTTP/end-to-end tests pass, including a real mock-server
failure/recovery sequence that emits only the later event. Fresh-cache Clippy for both changed
crates, CI-mode workspace tests (376 app tests), and workspace Clippy pass with warnings denied.
Computer Use verified the rebuilt app renders all nine clips at 6.6 MB. A short real-match League
endpoint interruption and the following match remain on the final manual acceptance list.

## Checkpoint (2026-07-18): bounded remote HTTP operations

The combined audit's M-05 is fixed. Desktop control requests now share a client with a five-second
connect timeout, 15-second read-idle timeout, 30-second total deadline, and redirects disabled.
Authenticated media streams use the same connect boundary plus a 30-second read-idle deadline
without a short total cap; upload requests receive a size-aware deadline based on a 256 KiB/s
minimum rate (60-second floor, 24-hour ceiling). Token-free object uploads keep a separate client.

All Cloud and osu! success JSON is streamed through a 4 MiB bound, diagnostic/error bodies through
64 KiB, and avatars through their existing 2 MiB image bound. The reader rejects deceptive
`Content-Length` values before buffering and enforces the same cap chunk by chunk. Cloud connect,
identity, listing, clip status, visibility, upload controls, assets, and osu! token/user/score
requests no longer use fresh default clients or unbounded `json`/`text` reads. Cloud listing stops
at 100 pages / 10,000 unique clip ids and returns a visible truncation warning. The loopback League
client adds connect/read deadlines and rejects JSON over 4 MiB.

Plan commit `acb3326`; implementation commit `3a51d1b`. Three bounded-reader/deadline tests, 15
upload tests, 40 Cloud tests, five osu! tests, 22 League unit tests plus its HTTP integrations, and
the cloud-library UI contract pass. Fresh-cache Clippy for both changed crates, CI-mode workspace
tests (370 app tests), and workspace Clippy pass with warnings denied. Computer Use verified the
rebuilt app renders all nine clips at 6.5 MB. Real Cloud/osu!/League continuity remains on the
manual acceptance list because it requires live accounts and a running game.

## Checkpoint (2026-07-18): recoverable settings startup

The combined audit's M-03 is fixed. Startup now distinguishes a first-run missing file from an
unreadable path and structurally invalid JSON/settings. Every successful replacement first
publishes the prior valid bytes atomically as `settings.json.bak`. A missing or invalid primary
recovers that last-known-good copy; proven-invalid files are moved to unique `.corrupt.<pid>.<n>`
siblings, while unreadable paths are left untouched. If neither generation is usable, Clipline
uses safe defaults only with an explicit diagnostic naming the preserved/quarantined files.

Normal saves refuse to replace an existing primary that cannot first be read and validated, so a
transient sharing/permission problem cannot turn a later save into silent data loss. Field-level
legacy repair remains on the normal path. Recovery diagnostics are held until `frontend_ready`
and drained once into the persistent renderer error area, avoiding setup-time events emitted
before WebView listeners exist.

Plan commit `00cf25a`; implementation commit `63dca68`. All 63 focused settings tests, the startup
warning unit test, and the UI readiness contract pass. Fresh-cache app Clippy, CI-mode workspace
tests (including 367 app tests), and workspace Clippy pass with warnings denied. Computer Use
verified normal startup with all nine clips at 6.5 MB, then launched a disposable corrupt profile
and visibly confirmed both the safe-default warning and its quarantined file before restoring the
normal profile. No manual-only acceptance test remains for this finding.

## Checkpoint (2026-07-18): transactional settings and credentials

The combined audit's M-02 is fixed. Backend-owned Cloud and osu! settings now stage a normalized
copy, persist it, and publish it to live memory only after the write succeeds. The main settings
save applies global hotkeys, the low-level keyboard hook, tray labels, and release autostart as a
transaction: any later persistence or recorder-commit failure restores the old settings file and
rolls back every already-applied runtime/OS side effect. Partial hotkey registration failures also
restore earlier removals and surface any rollback failure instead of silently leaving a mixed
configuration.

Credential replacement now snapshots the previous Windows Credential Manager value, writes the
replacement, and compensates if settings persistence fails. Obsolete Cloud and osu! credential
targets are first recorded as durable pending cleanup, then deleted; failed cleanup is retried by
the next status check rather than losing ownership. Renderer saves preserve these backend-owned
cleanup fields, and no secret is written to `settings.json`.

Plan commit `1cec26b`; implementation commits `99d5e7d` and `fc647fb`. The 57 settings tests,
57 app command tests, 40 Cloud tests, five osu! tests, and four credential-transaction tests pass.
Fresh-cache app Clippy, CI-mode workspace tests, and workspace Clippy pass with warnings denied.
Computer Use verified an unchanged Settings save reports `saved` in the rebuilt native app while
all nine clips remain visible. Installed-release autostart/hotkey rollback and real Credential
Manager migration/cleanup remain on the final manual acceptance list.

## Checkpoint (2026-07-18): authenticated upload origin boundary

The combined audit's M-01 is fixed. Every server-provided URL that receives the Clipline Cloud
bearer token—single-PUT content, direct-S3 presign control, and direct-S3 acknowledgement—must now
match the configured cloud's normalized scheme, host, and port. Cross-origin URLs, port changes,
HTTPS-to-HTTP downgrades, and embedded URL credentials are rejected before a request is sent.

Authenticated upload requests use a dedicated HTTP client with redirects disabled, so the cloud
cannot redirect a token-bearing create/control request elsewhere. Token-free presigned object
storage PUTs retain a separate client and remain cross-origin capable; the existing two-server S3
test proves that intended path still works.

Plan commit `0d9561f`; implementation commit `716b3d3`. All 15 upload transport tests pass,
including a real redirect target that receives zero requests and same-origin/cross-origin/port/
scheme cases. Fresh-cache app Clippy, CI-mode workspace tests, and workspace Clippy pass with
warnings denied. Computer Use verified the rebuilt native app renders all nine clips and
Local/Cloud controls at 6.7 MB idle RAM. A normal upload against the real configured cloud remains
covered by the existing manual cloud-upload acceptance test.

## Checkpoint (2026-07-18): replay-cache lifecycle safety

The combined audit's M-06 is fixed. Disk replay segments now publish through owned temporary and
final-file guards, commit bookkeeping only after required eviction succeeds, and keep bookkeeping
consistent when an eviction fails partway through. Dropping a disk ring removes its entire unique
Clipline-owned run directory, including orphaned temporary files and its ownership record.

Each disk-cache run records the Windows process-instance identity (PID plus creation time) and its
creation timestamp. Startup scans only structurally valid Clipline run names, skips links/reparse
points, immediately removes definitively dead/reused instances, and gives missing, corrupt, or
unqueryable identities a 24-hour safety window. Bytes in every preserved run reduce the new ring's
quota. A prepared run remains under an RAII cleanup guard until recorder construction succeeds.

The periodic 2 GiB free-space check now passes through `finish_stream` and full-session
finalization before the recorder reports its primary low-space error; any secondary finish error
is retained in the report. Capture failures use the same path, and all fallible media-folder setup
now happens before recorder ownership begins.

Plan commit `c180bf2`; implementation commit `52eb9f4`. Sixteen buffer tests and 42 focused service
tests pass, including publication/eviction failures, live/stale/ambiguous run recovery, quota
accounting, constructor rollback, and low-space finalization. Fresh-cache Clippy for both changed
crates, CI-mode workspace tests, and workspace Clippy pass with warnings denied. Computer Use
verified the rebuilt native app renders all nine clips and Local/Cloud controls at 6.6 MB idle RAM.
Crossing the 2 GiB reserve during a real disk/full-session recording remains on the manual list.

## Checkpoint (2026-07-18): bounded cloud media cache

The combined audit's M-04 is fixed. Bulk cloud media now lives under LocalAppData rather than the
roaming settings tree. The first cache use migrates only valid 16-hex account namespace
directories from the legacy roaming root, skips reparse-linked directories, and leaves unrelated
legacy files untouched.

Cloud media is capped at 4 GiB per file, the cache at 10 GiB aggregate, and downloads reserve a
2 GiB free-space floor before allocating. Completed entries and their `.ok` markers are accounted
and evicted together in least-recently-used order. Cache hits refresh recency. In-flight and
returned playback targets receive 24-hour process leases; if only leased media could satisfy
pressure, the download fails clearly instead of invalidating playback.

Download temporaries use unique `create_new` paths and an ownership guard. Pruning deletes only
Clipline-patterned temps older than one day, never an active or arbitrary `.tmp`, and recursive
accounting refuses symlinks/reparse points. Publication and capacity accounting are serialized.

Plan commit `dddb9cd`; implementation commit `d54426b`. Forty focused cloud tests, fresh-cache app
Clippy, CI-mode workspace tests, and workspace Clippy pass with warnings denied. Computer Use
verified the rebuilt app renders all nine clips and Local/Cloud controls at 6.4 MB idle RAM. A real
multi-clip cloud eviction/playback run remains on the manual acceptance list.

## Checkpoint (2026-07-18): bounded large-file transforms and upload

The combined audit's H-05 and M-16 are fixed. File trim and audio-selection remux now load only a
bounded finalized `moov` box, retain the source file's absolute sample offsets, and copy media with
a 64 KiB buffer. Multi-track audio mixing decodes one Opus packet per selected track at a time,
spools encoded mixed packets to a unique file, and muxes source video plus spooled audio without
materializing the MP4. Clipboard sharing uses these file APIs instead of a source/output `Vec`.

Cloud upload now owns a path/size/checksum payload rather than bytes. SHA-256 is computed in a
streaming pass, single PUT uses a streaming request body, and resumable proxy/direct uploads seek
and read only one part at a time. Server part sizes above 64 MiB are rejected before allocation.
Original uploads use the source directly; selected-audio variants use reserved `.tmp` files that
are removed on every ordinary exit, while abandoned Clipline-owned temps older than one day are
reclaimed without touching unrelated or active files.

Every file transform rejects source/target identity through Windows file ids (so distinct hard
links are safe), writes to a unique `create_new` sibling, flushes/syncs, and publishes with an
atomic replace only after finalization. Injected late failures preserve the prior target and clean
the partial output.

Plan commit `aa6e177`; implementation commit `db86efe`. The 100-test MP4 unit suite, 12 cloud
transport tests, selected-payload/clipboard tests, CI-mode workspace tests, fresh-cache changed-
crate Clippy, and workspace Clippy all pass with warnings denied. Computer Use verified the rebuilt
app opens with all nine local clips, Local/Cloud controls, and 6.4 MB idle RAM. No real cloud upload
or multi-gigabyte user-file operation was performed; those remain on the manual acceptance list.

## Checkpoint (2026-07-18): remove unsafe full-application elevation

The combined audit's H-01 is fixed by removing the privilege boundary rather than partially
filtering subprocess paths. Clipline no longer exposes a `restart_as_administrator` command,
invokes `ShellExecuteW("runas")`, accepts a privileged handoff argument, waits for an unelevated
parent, or offers a UAC action in the renderer. This also closes L-23: there is no elevated restart
that can discard the original command-line behavior overrides.

Elevated-game detection remains read-only and preserves process-instance identity, so Clipline can
still explain once per game process why Windows blocks focused hotkeys. The dialog now recommends
running the game without administrator privileges and has only a dismiss action. Building a
protected signed broker remains a possible future product feature, but the current per-user app
does not cross the administrator boundary.

Plan commit `65d1bb1`; implementation commit `5d06c21`. All 68 UI contracts, focused elevation and
Windows identity tests, CI-mode workspace tests, fresh-cache app clippy, and workspace clippy pass
with warnings denied. Manual acceptance still needs an actually elevated game process to verify
the final warning copy and absence of any UAC/restart action.

## Checkpoint (2026-07-18): cloud upload durability boundary

The combined audit's H-03 is fixed. Post-upload polling no longer treats the first successful
metadata response as proof that the clip is usable. It continues through `processing`, accepts
only explicit `ready`, treats explicit `failed` as terminal, and preserves the local clip on poll
timeout, HTTP error, visibility-update error, or any unknown state. Every such outcome persists the
remote id/link plus a reconcilable status and error instead of escaping through IPC while leaving
the saved upload record stuck at `processing`.

When delete-local-after-upload is enabled, a ready metadata response is still insufficient:
Clipline makes a no-redirect, authenticated `Range: bytes=0-0` request with five-second connect and
15-second total deadlines and requires at least one returned media byte. Local cleanup runs only
after that probe. It deletes the MP4 first, never touches sidecars if primary deletion fails, and
returns/persists primary or sidecar cleanup errors rather than silently discarding them.

Plan commit `876a778`; implementation commit `5323174`. The focused cloud suite passes with 32
tests covering processing/ready/failed outcomes, bounded media success/empty/missing responses,
reconcilable state, and primary-first cleanup failures. CI-mode `cargo test --workspace` and both
fresh-cache app clippy and workspace clippy pass with warnings denied. Computer Use verified the
rebuilt native app opens with all nine local clips and the Local/Cloud library controls intact; no
real upload was attempted because that would transmit user media.

## Checkpoint (2026-07-18): full-session writer backpressure

The combined audit's M-10 is fixed. Full-session output no longer receives deep-cloned GOPs through
an unbounded channel. Sealed segments are immutable `Arc<Segment>` values shared with the memory
replay ring; disk replay serializes the same value by reference. The writer channel holds at most
eight messages and reserves at most 128 MiB of exact video-plus-audio payload, including the
segment currently blocked in the writer. Capture uses `try_send`, so a slow or stalled output can
never block the capture loop.

If either queue limit is reached, Clipline stops accepting only full-session segments, continues
replay capture, finalizes the segments already accepted when Stop arrives, and returns a clear
full-session error to the app. Failed sends release their byte reservation. Writer-thread spawn
failure now propagates from `start_full_session` instead of panicking.

Plan commit `350db09`; implementation commit `5c3b810`. Focused tests cover exact byte reservation,
shared allocation identity, an over-budget segment, and a deliberately stalled writer filling a
one-slot queue while all replay GOPs continue buffering. CI-mode `cargo test --workspace` and
fresh-cache changed-crate plus workspace clippy pass with warnings denied. The live primary-monitor
WGC smoke timed out twice waiting for a desktop frame in this automation session; the other live
WGC/DXGI/MFT/WASAPI device tests passed on the first non-CI workspace run. Computer Use verified
the rebuilt native app opens with the nine-item library, hotkey rail, and 6.8 MB idle RAM; this VM
still cannot start a recording because no video encoder can be opened.

## Checkpoint (2026-07-18): recorder control and hotkey readiness

The combined audit's H-04 and M-19 are fixed. Runtime state now records the user's desired
recording state independently from the currently installed service sender. Game-detection restarts
reserve a monotonically increasing generation, spawn outside the runtime mutex, and install only
when both desired state and generation still match. Stop advances the generation even during the
sender-less restart gap, so it cannot be undone by a late replacement. A manual Start or newer
game/settings restart supersedes older work, and every rejected service receives an immediate
non-announcing Stop. Option errors still preserve an installed working recorder while invalidating
an older replacement when no sender is installed.

The low-level keyboard hook now creates its Windows message queue, calls `SetWindowsHookExW`, and
reports the real thread id or installation error before global hook state is published. The hook
waits for installer acknowledgement, unhooks if startup is abandoned, and has stored thread
identity for partial-install teardown. Mouse-hook or singleton-publication failure also tears down
the ready keyboard hook. Later settings updates now fail explicitly if the singleton is absent
instead of silently accepting a nonfunctional fallback.

Plan commit `d3b2183`; implementation commit `820c68f`. Focused coverage passes with 52 runtime
state tests and 12 hotkey tests, including deterministic Stop/Start/newer-restart races plus hook
success, failure, disconnect, and timeout. CI-mode `cargo test --workspace` passes and fresh-cache
workspace clippy passes with warnings denied. Computer Use verified the native hook starts without
an error, the live UI shows `Alt+F10`, and saving unchanged settings reports `saved`, exercising the
new hook-required update path against the installed singleton.

## Checkpoint (2026-07-18): destructive storage ownership boundary

The combined codebase audit's H-02 is fixed. Storage status, quota GC, and abandoned-recording
recovery no longer adopt every MP4 merely because it is in the configured media directory or one
of its direct children. A `<clip>.clipline.json` metadata document is now the per-file ownership
proof for newly authored replays and full sessions. Clipline creates it atomically before writing,
keeps it with recoverable recordings, carries it through collision recovery, skips stale marker
names during reservation, and removes it when a save fails or a session is deliberately discarded.

Quota and recovery ignore ambiguous unmarked MP4 and `.mp4.recording` files, including files in
custom-folder child directories. Existing finalized clips with Clipline marker or osu! enrichment
sidecars remain conservatively recognized for legacy compatibility; poster caches alone are not
ownership proof. Recording recovery requires the explicit ownership document, handles mixed-case
`.MP4.RECORDING` suffixes, and moves the document when a recovered filename needs a collision
suffix. The library continues to display unmarked MP4s for compatibility, but background storage
maintenance cannot delete them.

This also closes combined finding L-04: recovery detects and removes the `.recording` suffix with
the same case-insensitive comparison while preserving the original MP4 stem. The dedicated
`recovery_handles_mixed_case_recording_suffixes` fixture proves `Session.MP4.RECORDING` recovers as
`Session.MP4` rather than aborting the pass.

Plan commit `7dfc10a`; implementation commit `234f6af`. The focused storage suite passes with 23
tests, focused service coverage passes with 37 tests, CI-mode `cargo test --workspace` passes, and
fresh-cache workspace clippy passes with warnings denied. Computer Use opened the rebuilt app and
confirmed the existing nine-clip library and quota status render normally. A new replay could not
be recorded on this VM because no video encoder can be opened; marker creation and unrelated-file
preservation are covered through controlled filesystem tests.

## Checkpoint (2026-07-18): MP4 untrusted-input hardening

The first `CODEBASE_AUDIT.md` remediation batch fixes H1, M19, and M20 in `clipline-mp4`.
Malformed extended-size boxes now stop the tolerant walker through checked offset arithmetic,
including forged parent ranges and trim-side box-end conversion. Sample-table entry counts are
validated against their containing boxes before allocation; per-track metadata is capped at four
million samples (more than 18 hours at 60 FPS); and compressed `stts` durations expand only to the
already-validated `stsz` count.

Fragment construction is now fallible when sample sizes, payload totals, sample counts, or signed
`trun` data offsets cannot be represented. In-memory fragments use the same 8/16-byte `mdat`
header selection as streaming writers, large-header offsets are included in `trun`, and ordinary
box construction rejects sizes that would previously truncate through `as u32`. The in-memory
builder also writes directly into the final allocation instead of creating a second `mdat` payload
copy.

Plan commit `5d2fdf6`; implementation commit `14d1f90`. The focused MP4 suite passes with 100
unit/integration tests, CI-mode `cargo test --workspace` passes, fresh-cache MP4 clippy and full
workspace clippy pass with warnings denied, formatting and diff checks pass. No multi-gigabyte
fixture is required: boundary tests use forged metadata and synthetic sample-size records.

Computer Use acceptance opened the known three-audio-track `clip_1784329112.mp4`, confirmed video
playback advanced past ten seconds with the expected `2/3 selected` audio state, exported the
default keyframe-aligned range, and reopened the resulting 33.4-second / 2,591,953-byte trim. The
trim exposed all three audio tracks and playback advanced past ten seconds. The acceptance artifact
is `2026-07-17 15-52/clip_1784329112_trim_001797_035204.mp4`. A fresh Save Replay could not be
exercised in this VM: the running app reports that no video encoder can be opened, and neither a
system nor local packaged FFmpeg binary is present to activate the software H.264 fallback.

## Checkpoint (2026-07-18): elevated-game Save Replay hotkeys

An Arknights: Endfield report said Save Replay worked only after tabbing out. The reporter's UAC
prompt identifies the boundary: Endfield runs elevated while Clipline normally runs at medium
integrity, so Windows UIPI prevents Clipline's low-level keyboard hook from observing input aimed
at the focused game. Running Clipline as administrator was confirmed as the user workaround.

Clipline remains `asInvoker` by default. Game-detection events now query the detected process token
through safe Win32 wrappers and flag the blocked state only when the game is elevated above
Clipline. The frontend shows one in-app explanation per game PID and offers an explicit Restart as
Administrator action, warning that the rolling buffer resets. Acceptance launches the same
executable through the `runas` verb with the current PID; the elevated child waits for the normal
instance to exit before starting Tauri, avoiding overlapping recorders and the single-instance
race. Clipline exits only after Windows successfully creates the replacement, so a denied or
cancelled UAC request leaves it running normally. Future launches remain non-elevated.

Focused elevation/Win32/UI tests, CI-mode `cargo test --workspace`, fresh-cache workspace clippy
with warnings denied, formatting, and diff checks pass. Computer Use could not attach because its
native pipe returned OS error 2. A live UAC attempt timed out without approval and verified the
normal PID remained alive with no replacement; accepting UAC and visually confirming the elevated
replacement/dialog remain the final native checks.

PR #87 review hardened the handoff further: only a confirmed-gone parent may skip the wait,
handoff failures abort before Tauri starts, protected-process token query failures warn
conservatively, and the frontend retries queued warnings while closing stale ones. Later
passes keep the elevation dialog open after UAC cancellation, block dismiss/Escape while the
restart is in flight, restore the warned PID if the dialog closed during that wait, reconcile
the dialog after in-flight clears (so a game that exited during UAC cannot leave a stale
modal), and re-enable controls when restart returns false.

The final PR review now binds both elevation handoff and frontend warning suppression to a Windows
process instance (PID plus kernel creation timestamp), rather than a reusable PID alone. An
elevated replacement verifies that identity on its owned parent handle before waiting, and the UI
keys its once-per-process warning cache with the same identity. PR #87 merged as `1bb1090`; Nightly
0.1.36 is the first updater build containing the elevated-game hotkey recovery.

## Checkpoint (2026-07-18): Nightly 0.1.35

Nightly 0.1.35 contains PR #86. It ships the Proxmox/Windows VM software H.264 fallback,
active-encoder status, safer Discord/output-audio defaults, long-session capture-cadence fixes,
and mixed-output selection preservation. The previous public nightly was 0.1.34, so the app and
Tauri versions were bumped for updater delivery. The standalone installer also advances its
pinned Microsoft WebView2 Fixed Version Runtime patch from 150.0.4078.48 to 150.0.4078.83.

## Checkpoint (2026-07-18): long-session burst timestamp fix

A 0.1.34 user report described long VOD playback occasionally jumping to 00:00 after an
arbitrary seek. The supplied `session_1783827199.markers.json` is internally consistent: 91
ordered, unique, in-range markers over 2022.944 seconds with a constant recording offset. The
matching 2,103,075,867-byte MP4 downloaded with SHA-256
`4A1DB0A25A8435443F7238D9985090D764407694C5BA52EA361F2412D2F68BAA`. FFprobe accepts its H.264
video and two Opus tracks, every video packet timestamp is strictly increasing, all sampled seeks
from 60 through 2000 seconds land on the expected preceding keyframe, the maximum keyframe gap is
0.65 seconds, and a full 33:43 video/audio decode completes without codec errors. Markers,
keyframes, sample indexes, and bitstream corruption are therefore ruled out for this artifact.

The artifact did expose a reproducible recorder defect. It contains 1,265 consecutive video-frame
gaps below one millisecond, all exactly 0.1 ms; several cluster around the reported 15-minute area.
`CadencedCapture` emitted a scheduled duplicate when WGC timed out, then accepted a real frame
whose presentation timestamp still belonged to that filled cadence slot and forced it to
`last_pts + 0.0001`. This produced extra near-zero-duration samples and an average frame rate above
the configured 60 FPS. `CadencedCapture` now retains an early real frame as the latest texture and
yields a bounded timeout to the service loop before reading again, so save/stop handling stays
responsive while a stale WGC queue drains. Its retry budget preserves the existing wall-clock
deadline; successful real frames advance the same wall anchor by their PTS delta; and overloaded
conversion/encoding skips missed cadence slots instead of letting video PTS drift behind wall time
and audio. Six focused tests cover idle duplication, stale-frame yielding/data reuse, delayed WGC
delivery, and time spent in the encoder between capture calls.

This timing defect is a plausible WebView2 stressor, especially because the supplied file has a
1.48 MB tail `moov` and Clipline plays it through Tauri's range-based asset protocol, but the exact
seek-to-zero chain is not yet proven. Computer Use could not attach in the final reproduction pass
because this thread's native pipe returned OS error 2. Do not claim the player reset itself was
visually reproduced or fully fixed until a fresh native session exercises this artifact. The
validated file is hard-linked without an extra 2 GB copy at
`C:\Users\dain9\Videos\Clipline\Imported seek repro 1783827199\session_1783827199.mp4`.

The bounded PR #86 review stopped cleanly after pass 3. It also fixed the split-audio helper that
normalized the new `output + microphone` default into microphone-only output. Review-fix commits:
`56f2339 docs: plan PR 86 review fixes`, `97dbd79 fix(capture): yield while dropping stale frames`,
`42a2744 fix(player): preserve mixed output selection`, and
`12201c3 fix(capture): keep cadence aligned with wall clock`.

Focused tests, the CI-mode full workspace suite, fresh-cache workspace clippy with warnings denied,
formatting, and diff checks pass. The unchanged live
`captures_monotonic_gpu_frames_from_primary_monitor` device test timed out twice waiting for a
desktop update after the app was stopped; other live WGC tests passed. Treat that as an environment
signal to rerun with an actively changing desktop, not as validation of this cadence patch.

## Checkpoint (2026-07-17): Discord audio safety-track default

A user report that Discord stopped recording after a recent update was reproduced as a playback-
selection regression, not loss from the mixed speaker capture. With Experimental app audio tracks
enabled, Clipline enumerates process audio sessions only when the recorder starts. A native
`ffplay` process started afterward was absent from the per-process marker metadata but remained
audible in the mixed Output Audio safety track. In the final five seconds of
`C:\Users\dain9\Videos\Clipline\2026-07-17 15-52\clip_1784329112.mp4`, mixed output measured
-33.1 dB mean/-30.0 dB peak while the stale startup Media Player track measured -91.0 dB
mean/-84.3 dB peak.

Nightly 0.1.34 commit `dc7250e` changed clip opening to prepare every default audio track. The
existing split-track default excluded mixed Output Audio whenever any startup process track
existed, so the review player could switch from audible stream zero to stale process tracks and
make late-start Discord appear unrecorded. Split-track clips now default to mixed Output Audio plus
non-process inputs such as the microphone; selecting individual app tracks remains available and
mutually exclusive with mixed output. Runtime process discovery is still a separate, larger
enhancement. The focused `player_core` regression test covers the safe default.

## Checkpoint (2026-07-17): Proxmox VM software H.264 fallback

Clipline can now record in Windows VMs that support WGC but expose neither a D3D11 video
processor nor a hardware video encoder. The existing hardware paths are unchanged and preferred.
The fallback reads WGC BGRA textures through a staging resource, performs deterministic limited-
range Rec.709 BGRA-to-NV12 crop/scale conversion in neutral Rust, and pipes NV12 to the LGPL
FFmpeg `h264_mf` encoder with `-hw_encoding 0`. `h264_mf` must pass a real one-frame probe before
the candidate is offered.

Verified live in this Proxmox Windows 11 VM on Microsoft Basic Display Adapter: Clipline ran at
1280×800/60 FPS, spawned `h264_mf` in forced software mode, saved three replays, populated their
Library thumbnails, and produced a validated 60.6-second H.264 MP4 with limited-range BT.709
metadata. The FFmpeg mux round-trip integration test exercised both SVT-AV1 and Media Foundation
software H.264. No Proxmox PCI passthrough, IOMMU, or virtual-GPU flag is required for this path;
its tradeoff is CPU usage, so reducing FPS/resolution is the first tuning lever.

Native Computer Use acceptance then saved and reviewed a fresh fourth replay at
`C:\Users\dain9\Videos\Clipline\2026-07-17 15-08\clip_1784326197.mp4`. Play/pause, click-seek,
playhead dragging, and post-scrub playback all worked without visible corruption. The 60.36-second
file is H.264 1280×800 limited-range BT.709 with two stereo Opus tracks and decodes cleanly; both
audio inputs were silent in this run. A five-second steady-state sample measured Clipline plus its
FFmpeg child at roughly 120% of one logical core (about 15% of this eight-logical-processor VM),
confirming the expected CPU cost rather than iGPU acceleration. Acceptance also caught that the
frontend discarded the backend's active encoder label, so Automatic mode could not identify the
selected fallback. The UI now retains the status event's encoder and exposes
`Stop recording · Software · H.264` on the active recorder control.

Implementation commits on `build-run-app` begin at
`5f354ab docs(capture): plan software VM encoder fallback`. The local ignored
`apps/clipline-app/ffmpeg/` directory contains the 2026-07-17 BtbN LGPL shared build used for live
acceptance. Keep distributing FFmpeg as a separate process and never add GPL encoders.

## Checkpoint (2026-07-16): repository simplification pass

Nightly 0.1.34 contains PRs #83 through #85. It ships the transactional reliability and long-MP4
fixes, resilient seeking with fast audio-only sidecar switching, continuous quiet-audio capture,
the dead-code/public-surface reduction, and the accepted arrow/J/L review-navigation remap. The
previous public nightly was 0.1.33, so the app and Tauri versions were bumped for updater delivery.

The primary checkout is on `main` at the same commit as `origin/main`. A conservative cleanup
removed unused preview readback, mixed-loopback audio, PCM mixing, MP4/buffer wrappers, generated
browser snapshots, and completed scratch notes. Internal buffer, event, League, and storage crates
now expose one root API instead of duplicate public module paths. No runtime behavior, dependency,
configuration, or persistence changes are intended.

Review-player navigation now uses left/right arrows for five-second seeks (Shift for one second)
and J/L for frame-aligned ten-frame steps. Automated contracts and manual acceptance pass. Local
capture data under `.gsi-spike/` remains untracked and must not be cleaned. `cargo test
--workspace`, fresh-cache workspace clippy with warnings denied, formatting, and diff validation
all pass on Windows.

## Checkpoint (2026-07-15): fast audio sidecar switching implemented

The whole-video review preview path has been replaced end to end. The original `<video>` now stays
loaded while selected audio tracks are extracted to reusable audio-only MP4 sidecars and played by
synchronized hidden audio elements. Manual acceptance on the reproduced 31-minute clip remains.

### Workspace and preservation constraints

- Active branch: `sidecar-sync-policy`
- Active worktree:
  `C:\Users\dain\.paseo\worktrees\1qv1k36q\friendly-sheep`
- The original checkout at `C:\Users\dain\Projects\clipline` has user-owned uncommitted changes in
  `apps/clipline-app/tests/player_core.rs`, `apps/clipline-app/tests/ui_contract.rs`,
  `apps/clipline-app/ui/index.html`, `apps/clipline-app/ui/player-core.js`, and
  `apps/clipline-app/ui/review-player.js`, plus untracked `.gsi-spike/`. Never overwrite, stage, or
  clean those changes. Continue only in the isolated worktree.

### User-visible state

- The rapid right-arrow/forward-seek reset was fixed by making the logical seek target
  authoritative across media events and source generations. The user manually confirmed this item
  appears fixed.
- Quiet WASAPI endpoints now synthesize timeline-continuous silence with one 20 ms capture-latency
  allowance. The real hardware sync test passed with approximately 11.7 ms maximum skew.
- Explicit audio switches are serialized/coalesced and no longer assign a preview to `video.src`.
  The directly playable first track stays on the original video; other non-empty selections use
  synchronized sidecars, and an empty selection is muted output.
- Every audible sidecar path is protected from the total 2 GiB LRU cache while active. The only
  known orchestration limitation is that an already-running FFmpeg extraction is not cancelled;
  its stale result may populate cache but cannot activate.

### Diagnosis and approved architecture

The reproduced 31:31, 1.88 GiB clip exposed the root cause: each uncached selection read the whole
source, rebuilt another full MP4 containing copied video, wrote roughly 1.9 GiB, and reloaded the
video element. That creates about 3.8 GiB of disk traffic, several GiB of live buffers, and cache
thrashing.

Live measurements with the packaged FFmpeg:

- one audio track copied to audio-only MP4: 1.87 s, 23.9 MB;
- two tracks copied in one FFmpeg process: 0.50 s, 47.7 MB total;
- two tracks decoded/mixed/re-encoded to one audio-only MP4: 15.0 s.

The user approved an approximately 0.5-to-2-second first uncached switch and near-instant cached
switches. The approved design keeps the original `<video>` loaded, caches one stream-copied
audio-only MP4 per embedded track, and plays selected tracks through synchronized hidden audio
elements. The video remains the authoritative clock with a 100 ms drift threshold.

Read these documents completely before continuing:

- `docs/superpowers/specs/2026-07-15-audio-sidecar-switching-design.md`
- `docs/superpowers/plans/2026-07-15-audio-sidecar-switching.md`

### Completed sidecar work

The design and all six implementation tasks are committed or ready in the current cleanup commit:

- `f4a08779` — `docs(player): design fast audio sidecar switching`
- `a53a83c8` — `docs(player): plan fast audio sidecar switching`
- `e1a947bf` — `feat(mp4): expose media track counts`
- `311dc21a` — `feat(player): prepare cached audio sidecars`
- `516aef21` — `fix(player): harden audio sidecar preparation`
- `7050c29b` — `fix(player): close audio sidecar publication boundaries`
- `4dd47e1` — `feat(player): define audio sidecar transport policy`
- `5a99b13` — `feat(player): add synchronized audio sidecar transport`
- `585553d` — `fix(player): switch audio without reloading video`

Completed behavior:

- `prepare_clip_audio_sidecars` accepts `{ path, audioTrackIds, protectedPreviewPaths }` and
  returns ordered `{ audioTrackId, path }` records.
- Per-track `audio-track-sidecar-v1` cache keys reuse a track across selection combinations.
- One FFmpeg process extracts all missing selected streams with explicit `0:a:N`, `-vn`, and
  `-c:a copy`; the new path never copies or maps video.
- Existing requested hits are protected before pruning, validated, touched, and reused.
- Outputs validate as exactly zero video tracks and one audio track before publication.
- Publication ownership remains armed across the blocking task and Tauri asset-scope calls. A
  failure removes only invocation-owned finals; collision winners and prior hits are never owned.
- Legacy clips without audio marker metadata use a bounded `Read + Seek` MP4 metadata reader that
  skips `mdat`. Finalized `moov` allocation is capped at 64 MiB, with malformed size/header/EOF
  coverage.
- The video is the authoritative clock. Sidecars force-align on activation and seek, mirror
  play/pause/rate, and correct ordinary drift only above 100 ms using one 500 ms timer while
  playing.
- User mute and volume are logical state independent of transport-level video muting. Original
  video audio is not silenced until every current-generation sidecar is playable and its play
  promise succeeds.
- Opening a clip selects every default review track, including the microphone, while the first
  embedded track starts immediately; the complete selection activates atomically after its
  sidecars are ready without reloading the video.
- Direct source playback follows audio stream index zero even when marker rows are reordered, and
  each source assignment keeps one removable error listener for its full lifetime.
- Validated sidecar cache hits retain their ordered result without a redundant second validation;
  validation/publication owns temporary-file cleanup on every failure path.
- Clip open/close, suspend, source release, replacement, and rename invalidate callbacks, stop the
  drift timer, pause sidecars, remove their sources, call `load()`, and release Windows file
  handles.
- The legacy `preview_clip_audio_tracks` command, whole-source reader/remuxer, combination cache
  key, preview-only writer, and FFmpeg video-copy/`amix` path have been removed. Old
  `audio-preview-*.mp4` files remain ordinary LRU eviction candidates.

Verification reported green at this checkpoint:

- `cargo test -p clipline-mp4 media_track_counts -- --nocapture`
- `cargo test -p clipline-mp4`
- `cargo test -p clipline-app audio_sidecar -- --nocapture`
- `cargo test -p clipline-app audio_preview_cache -- --nocapture`
- `cargo test -p clipline-app --test player_core audio_preview_queue -- --nocapture`
- `cargo test -p clipline-app --test player_core logical_seek -- --nocapture`
- `cargo test -p clipline-app --test ui_contract legacy_audio_preview -- --nocapture`
- `cargo test --workspace` — 775 listed tests, all green
- `cargo clean -p clipline-app`
- `cargo clippy -p clipline-app --all-targets -- -D warnings`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo fmt --check`

### Exact next steps

1. Launch this worktree with
   `CLIPLINE_FFMPEG=C:\Users\dain\AppData\Local\Clipline\ffmpeg\ffmpeg.exe`.
2. On the reproduced 31-minute clip, verify uncached one/multi-track switches take approximately
   0.5–2 seconds, cached switches are nearly immediate, and rapid selection changes apply only the
   newest selection.
3. While sidecars are active, verify seeking/right-arrow spam never reloads or resets the video;
   also exercise play, pause, scrub, playback rate, mute, direct fallback, empty selection, clip
   changes, and rename.
4. Force an extraction/load failure and verify the previously audible selection continues, then
   restart once to confirm total preview-cache pruning still respects active protected files.

## What this project is

Clipline is an open-source, lightweight, ad-free game recorder for Windows (see `ddoc.md`):
ShadowPlay-style replay buffer, **no DLL injection ever** (anti-cheat safety is the core
architectural bet), automatic timeline event markers via the League of Legends Live Client
Data API, Hybrid MP4 output, Rust core + Tauri UI.

## Current state (2026-07-09): a working tray recorder with a first-party review player

Thirty-five milestones executed (plans in `docs/superpowers/plans/*.md` — plan docs are kept there, all
completed task-by-task with strict TDD; read any of them to see the conventions in action):

1. **WGC capture** — monitor + window, GPU-side frames, QPC-anchored pts
2. **MFT H.264 encoder** — async hardware MFT (AMF on the dev box), GPU NV12 path, AVCC out
3. **WASAPI loopback audio** — system audio → real Opus (`shiguredo_opus`), silence gap fill
4. **A/V sync hardening** — stamp-derived MP4 timeline, one shared clock, `avsync` validator
   (real-engine test: −8.3 ms total drift)
5. **Tauri shell** — `apps/clipline-app`: tray app, replay-buffer service thread, **Alt+F10**
   global hotkey → `Videos\Clipline\clip_<unix>.mp4`, smart no-overlap saves
6. **Event markers** — League poller (1 Hz, quiet retry outside matches) → `MarkerLog` →
   `<clip>.markers.json` sidecars re-based to clip time; mock-server verified end-to-end
7. **Library + marker timeline** — clip list (duration/size/age/marker badge), in-app playback
   (H.264+Opus `<video>` works in WebView2 via the asset protocol), marker ticks with
   click-to-seek, path-validated delete
8. **Disk quota + auto-GC** — neutral storage manager scans `Videos\Clipline`, counts MP4s plus
   marker sidecars, enforces a default 10 GiB oldest-first quota after saves, protects the
   just-saved clip, and surfaces usage/quota/clip count in the UI. `--disk-quota-gb 0` disables
   GC; any positive number sets the GiB cap.
9. **Settings** — `%APPDATA%\Clipline\settings.json` persists capture target, buffer/replay
   seconds, bitrate, FPS, disk quota, and save hotkey. The in-app Settings panel validates and
   saves changes, restarts the recorder service with new recording options, rebinds the global
   hotkey, updates the tray label, and keeps the storage row on the active quota.
10. **Trim/export editor** — the player overlay now has in/out controls and exports a sibling MP4
    without touching the source clip. `clipline-mp4::trim_keyframe_aligned` parses Clipline's
    finalized H.264/Opus MP4 tables, aligns start backward and end forward to video keyframes,
    stream-copies selected samples into a fresh finalized MP4, and crops marker sidecars.
11. **Review player v2** — clips open in a two-pane review player with no native video chrome:
    dimmed-outside-trim timeline with draggable in/out edges and amber marker ticks,
    transport row (marker prev/next, ±5 s, play/pause, tenths readout, rate, volume),
    keyboard-first review (`Space`/`K`, `←→`/`J`/`L` 5 s / `Shift` 1 s, `,`/`.` 0.1 s,
    `I`/`O` trim at playhead, `M`/`Shift+M` markers, `Esc`), and an export row that shows the
    kept range live. There are deliberately no trim number inputs — position the playhead,
    then mark. The UI is split into `index.html` / `styles.css` / `player-core.js` (pure,
    DOM-free logic) / `main.js` (wiring); `player-core.js` is unit-tested **from Rust** via
    `boa_engine` (`tests/player_core.rs`), and `tests/ui_contract.rs` guards the DOM contract.
    (An earlier externally-authored workspace, `bd1c84f`, was reverted and redone this way.)
12. **Review player polish** (Outplayed comparison-driven) — typed marker chips
    (kill ✕ / spree ★ / objective ◆ / structure ▣ / info •, kind-colored, unknown kinds
    degrade to info), labeled time ruler with nice-step gradations, transport reordered to
    sit under the stage, human-first library labels ("Jun 11 · 10:25 PM" + marker digest,
    filename in the tooltip), focus mode (`F` hides the sidebar), live scrubbing
    (seek-throttled via the `seeked` event so WebView2 keeps painting; trim-handle drags
    ride the playhead and pause/resume playback).
13. **Session folders** — saves land in `Videos\Clipline\<session>\`: one folder per recorder
    run (label `YYYY-MM-DD HH-MM`, local time, fixed at service start) plus a dedicated
    `… league` folder per detected LoL match (the poller now sends
    `MatchStarted`/`MatchEnded`; `GameEnd` events also end the match session). Folders are
    created lazily at save time; exports stay siblings so they inherit the folder; the
    library groups by session with legacy root clips under "Earlier"; `reveal_clip` opens
    Explorer with the clip selected; storage status/GC scan root + one level and delete
    emptied session folders. assetProtocol needed a second glob
    (`**/Videos/Clipline/**/*.mp4`) for subfolder playback.
14. **Stage overlay transport** — the transport row moved onto the video as a translucent
    hover bar (gradient scrim, hand-authored inline SVG icons, no icon font/npm): pins while
    paused, fades after 2 s idle while playing (`PlayerCore.overlayVisible`, evaluated from
    the playhead rAF loop — no timers), hides on pointer-leave, wakes on pointer/keyboard.
    Volume is an icon + hover-expanding slider. `ui_contract` now requires `<svg` inside
    every transport button.
15. **Sidebar rail + header cleanup** — the hamburger collapses the sidebar to a 52 px
    icon rail (status dot, save, gear; `F` toggles; rail state survives clip open/close)
    instead of the old full-collapse focus mode. Header is two icon buttons (folder reveal,
    trash delete); Copy Path is gone (the path in `#pmeta` is selectable text) and Close is
    gone (click the active library row again, or `Esc`). Export is a scissors-"Clip" primary
    button. Delete confirmation is an in-app `<dialog>` (Delete left / Cancel right, user
    preference) — `ui_contract` bans native `confirm()`/`alert()` and the removed header ids
    outright.
16. **Settings page** — settings left the sidebar fold for a full-bleed tabbed page in the
    main pane (Capture / Recording / Storage / Hotkeys; name + description rows; one Save
    footer). Reached via the sidebar Settings row or the rail gear; exits via ✕, `Esc`
    (priority over closing the clip; player shortcuts are inert behind the page), or opening
    a clip. The open clip pauses and survives the round-trip. Field ids and the
    validate/save/restart wiring are unchanged from milestone 9.
17. **Display-region capture** — Capture settings now include `display_region`, persisted as
    `{ display_id, x, y, width, height }`. The settings page renders a virtual desktop map with
    draggable/resizable region box, numeric pixel fields, and right-click menu actions
    (Align: left/right/top/bottom/center; Set to Display: enumerated Win32 displays). The
    recorder enumerates monitors with `EnumDisplayMonitors`, captures the selected monitor with
    WGC, derives a safe in-frame crop from virtual-desktop coordinates, and crops GPU-side in the
    D3D11 video processor before MFT encode. This is intentionally a single-display region crop;
    stitched regions spanning multiple monitors are still out of scope. Verified locally with
    `CARGO_TARGET_DIR=target\codex-test cargo test --workspace`,
    `CARGO_TARGET_DIR=target\codex-test cargo clippy --workspace --all-targets -- -D warnings`,
    and a static Chrome screenshot harness for the settings UI.
18. **Hotkey recorder** — Settings > Hotkeys no longer asks users to type shortcut strings.
    `#set-hotkey` is a read-only recorder: focus/click it, press F1-F11/F13-F24 with optional
    Ctrl/Alt/Shift, and the UI writes the normalized shortcut (`F10`, `Ctrl+Alt+F9`, etc.)
    through the same validate/save/rebind path. Modifier-only input prompts for an F-key,
    `Escape` cancels, F12 is rejected as debugger-reserved on Windows, and invalid keys stay in
    recorder mode with inline status. The pure formatter lives in `ui/player-core.js` and is
    covered by `tests/player_core.rs`; `ui_contract` requires the read-only recorder/status
    markup.
19. **Settings UX cleanup** — the display-region map no longer has its own internal scrollbars;
    it computes a static height from the virtual desktop shape and lets the settings page own any
    scrolling. Recording settings now read in user terms: replay history, save length, video
    quality, and smoothness. Recording controls use sliders with human summaries and visible scale
    markers, and quality snaps to Compact/Balanced/Sharp/Maximum preset stops. The underlying ids
    and persisted settings values are unchanged.
20. **Recording controls cleanup** — the user-facing Replay history control is gone; Clipline keeps
    the internal rolling buffer at two minutes and exposes only Save length, capped at 5 sec-2 min
    with 30 sec / 1 min / 2 min presets. Smoothness now has 30/60/90/120 FPS stops. The Settings
    page no longer has the top-right X button, so the bottom-left Settings control is the close
    affordance. The sidebar now shows a clickable capture status (`Capturing Desktop`, window, or
    display region), storage/quota/clip count, and Save Replay; it no longer shows buffered seconds,
    MB, or GOP diagnostics. The new `set_recording` Tauri command stops/starts the recorder from
    that status control. Stopping intentionally clears the rolling replay buffer, and internal
    settings restarts do not emit a stale stopped status.
21. **Audio device controls + mic capture** — Capture settings now include Audio output and
    Microphone controls. Users can keep system/output audio on or off, select default or explicit
    render/capture endpoints, set output and mic gain from 0-200%, enable microphone capture, and
    choose Mono mic handling with a checkbox. When output and mic are both enabled, the recorder
    mixes them into one normal Opus track so the in-app player and regular video players hear both;
    single-source output-only or mic-only captures still use the normal WASAPI Opus source. The mic
    path accepts common WASAPI float/PCM formats and resamples to Opus' 48 kHz timeline. Capture
    also has a live Test mic monitor: the button toggles to Stop testing, plays the selected mic
    back through Web Audio, and shows a live level meter. Output audio remains enabled by default;
    mic capture is opt-in for privacy.
22. **Media folder settings + Explorer fixes** — Storage settings now has a Media folder path.
    The recorder service, library listing, delete/export validation, storage quota/status, and
    folder-opening commands all use the same persisted root instead of independently assuming
    `Videos\Clipline`. The default is still `Videos\Clipline`; changing it restarts the recorder
    and creates the folder before saving settings. The review header's folder button opens the
    containing folder directly, and the Storage tab uses a native Choose Folder picker to set the
    media root.
23. **FFmpeg encoder matrix** (ddoc §4) — recording is no longer MFT-H.264-only. `clipline-mp4`
    is codec-aware (`VideoTrackConfig::{h264,hevc,av1}` → `avc1`/avcC, `hvc1`/hvcC, `av01`/av1C;
    HEVC PTL parsed from the SPS, AV1 profile/level/tier from the sequence-header OBU; trim is
    codec-agnostic). `clipline-capture` gained neutral `hevc`/`av1` bitstream modules and an
    FFmpeg **subprocess** encoder: `FfmpegVideoEncoder` spawns a bundled `ffmpeg.exe`, pipes NV12
    in (GPU frames are converted BGRA→NV12 on the GPU via the existing `VideoConverter` then read
    back through a staging texture), and a reader thread frames the elementary stream into access
    units (`framing.rs`: Annex B by VCL NAL for H.264/HEVC, IVF temporal units for AV1). The probe
    (`ffmpeg.rs`) locates `ffmpeg.exe` and reports `{h264,hevc,av1}_{nvenc,amf,qsv}` + `libsvtav1`
    by parsing `-encoders` and test-encoding each hardware encoder. `probe.rs` now carries an
    `EncoderApi` axis (Mft vs Ffmpeg) and `rank_encoders(caps, decodable, preference)` — backend
    merit, MFT preferred over FFmpeg for the same combo, Auto restricted to player-decodable codecs
    and now H.264-first for playback compatibility. The recorder walks the ranked candidates until one opens (behind
    `Box<dyn Encoder>`), reports the active encoder in the sidebar status, and warns on explicit
    fallback. Settings has one Encoder dropdown listing the machine's real backend×codec combos;
    the UI probes WebView2 (`canPlayType`) for HEVC/AV1, marks undecodable codecs "(limited
    playback)", and reports the decodable set so Automatic never records an unplayable clip.
    **The subprocess approach was chosen over linking libavcodec** (deliberate revision of the
    plan): zero unsafe FFI, version-robust, cleanest LGPL boundary. Decisions, sharp edges, and
    the not-yet-done parts are below.
24. **Custom game detection foundation** — Settings now has a Games tab with built-in profile
    placeholders and a custom game workflow: Add Custom Game scans visible top-level windows,
    records process path/exe/title metadata, and saves enabled custom rules under
    `%APPDATA%\Clipline\settings.json`. A background detector enumerates visible windows every
    2 seconds and, when a saved custom game is running, restarts the recorder onto that concrete
    WGC window handle; when it disappears, Clipline falls back to the normal Capture target. This
    remains no-injection/no-memory-read: only Win32 window/process metadata plus WGC window capture.
    The sidebar/status surface reports `Capturing Game: <name>` while a custom game override is
    active. Windowed game capture uses the HWND client rect, so title bars/borders are excluded
    from saved replays. The WGC frame pool now respects per-frame `ContentSize` and recreates on
    capture-item resize; the NV12 converter rebuilds its video processor when the client texture
    size changes, scaling resized windows into the fixed MP4 track instead of artifacting or
    clipping to the first size. The review player also renders clips inside an aspect-locked
    `#stage-frame`, so WebView's `<video>` element cannot add top/bottom letterboxing when the
    available stage area is slightly off from the clip's aspect ratio. Custom game detection now
    owns per-window capture selection in the UI, so the old manual "Window title" capture target
    was removed from Settings > Capture while backend/CLI compatibility remains. The fallback
    Capture target dropdown lists available displays first and keeps the editable `SET REGION`
    option at the bottom; display selections persist as full-monitor display-region captures.
    - Settings > Games now has a manual Detect Games workflow beside Add Custom Game. Both flows
      open modal dialogs instead of inline panels; Detect Games scans Steam manifests only, shows
      unchecked candidates, dedupes existing custom games, and appends selected rows as normal
      Custom games using the existing save-to-apply flow. Saved custom games render in a compact
      scrollable list with each row's recording-mode toggle on the right.
25. **Full-session game recording** — Each saved custom game persists its own recording-mode
    preference (`replays_only` default, `full_session` selectable). Games set to full session start
    a shared-encoder Hybrid MP4 sink when the detected window becomes the active capture target,
    while continuing to feed the replay ring so Save Replay still works. The session sink now runs
    on a dedicated writer thread: sealed GOPs are cloned once and queued after the replay ring push,
    so disk stalls or secondary file-write failures cannot abort primary replay capture. The MP4
    writer is initialized lazily on the first queued GOP so codec parameter sets discovered from
    the first HEVC/AV1/H.264 packets land in the final `hvcC`/`av1C`/`avcC`, and segment muxing uses
    borrowed sample slices instead of per-sample `Vec` copies. Full sessions finalize
    `session_<unix>.mp4` in the run's session folder on game disappearance, target switch, service
    stop, capture end, or clean shutdown; if encoder finish fails, the temp session is discarded
    with a warning rather than emitted as a complete recording. The on-disk file uses a temporary
    `.mp4.recording` suffix until finalized so the Library cannot open an in-progress fragmented
    recording. Non-empty orphaned `.mp4.recording` files are recovered to `.mp4` once per app
    process on launch, empty ones are removed, active recording bytes count toward storage usage,
    and GC avoids deleting the rest of the library when a protected full session alone exceeds
    quota. Recovery deliberately does not run on every recorder restart; custom-game target
    switches can overlap old/new service threads, and a repeated sweep can rename the active temp
    file before the old thread finalizes it. Finalization also treats "temp missing but final file
    already exists" as success so any session caught by that race is still emitted into the
    Library. Full sessions use the same marker sidecar, quota cleanup, library refresh, and
    saved-event path as manual replays, and the library labels them as "Full session".
26. **Game plugins + League auto-recording** — Game-specific behavior now sits behind a built-in
    plugin registry (`apps/clipline-app/src/game_plugins.rs`) instead of hardcoded UI/settings
    branches. Settings persist generic plugin state under `games.plugins.<plugin_id>` with
    enabled + recording-mode fields, and the frontend renders Settings > Games from the backend
    `list_game_plugins` catalog. The first plugin is `league_of_legends`: it matches only the
    real in-game `League of Legends.exe` top-level window, not `LeagueClientUx.exe` or Riot
    launcher windows, so champion select/client activity does not start full-session recording.
    League is enabled by default and defaults to `full_session`; when the match window appears,
    Clipline switches capture to that window and starts a shared-encoder session recording, then
    finalizes it when the window disappears. Custom games remain as the generic fallback layer
    beneath plugins.
27. **Plugin event sources + in-game hotkey fallback** — Built-in game plugins can now expose an
    optional event-source spawner in addition to their window matcher. The recorder carries the
    active built-in plugin id in `ServiceOptions` and asks that plugin for markers; League owns the
    Live Client Data API poller, while custom games record with no marker source unless a future
    plugin adds one. Save Replay now also has a Windows `WH_KEYBOARD_LL` fallback hook, kept in sync
    with the Settings > Hotkeys shortcut, so games that suppress Tauri/Win32 registered global
    shortcuts still reach the recorder. All save triggers share a short debounce to avoid double
    saves when both hotkey paths fire.
28. **Explicit SDR color metadata** — Desktop/game captures are no longer left to driver,
     encoder, or player color-range inference. The WGC BGRA path is treated as full-range RGB
     Rec.709 and the D3D11 video processor converts to limited-range NV12 Rec.709; MFT and FFmpeg
     encoders receive matching color attrs/flags, and `clipline-mp4` writes `colr`/`nclx` sample
     entry metadata. A real smoke recording now probes as `color_range=tv`,
     `color_space=bt709`, `color_transfer=bt709`, and `color_primaries=bt709`.
29. **Startup on Windows login** — Settings now has a General tab with an "Open on startup"
     toggle. When enabled, Clipline registers itself in the Windows Run registry key
     (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) via `tauri-plugin-autostart`,
     passing `--autostart` so launches from the registry start minimized to the tray instead
     of opening the main window.
30. **Audio track splitting v1** — Output audio is split by current Windows render-session
     process using process-loopback capture, so game/Discord/Spotify/browser audio can land in
     separate Opus tracks. Clipline keeps a mixed Output Audio track first as a playback/export
     safety track, then app/process tracks, then microphone when enabled; when the experimental
     "app audio tracks" Capture setting is off, only the mixed Output Audio track is recorded.
     That setting defaults off.
      Electron-style apps that emit
      multiple child-process audio sessions are grouped by same-executable root process before
      process-loopback capture, so Discord should appear once instead of as renderer/audio-service
      duplicates. Launcher parent sessions (for example Steam) are dropped when a child process
      also has its own audio session, because process-loopback captures the target process tree and
      otherwise records the game twice with a small offset. Clipline also filters its own
      `clipline-app` process out of split app-audio tracks so replay-save notification sounds are
      not selected as a separate default source. Mid-stream buffered replays advertise a one-frame
      (20 ms) Opus pre-skip so cold decoders discard the first-frame startup artifact instead of
      playing it as a short burst at clip start. The
      process-loopback activation path uses an agile completion handler and an owned `VT_BLOB`
      activation payload; the dev machine reproduced heap corruption when that blob pointed at
      stack memory. Saved
     replays and full-session recordings write `audio_tracks` metadata into marker sidecars, the
     review deck exposes an expandable track checklist, and the upload dialog lets users choose
     which tracks to include. Single-track and muted selections are stream-copy remuxed through
     `clipline-mp4::remux_with_selected_audio_tracks`; multi-track share/upload selections are
     exported through the native Opus mixer so external players receive one audio stream. New audio
     sessions that appear after recording starts are not discovered dynamically yet.
31. **Mouse hotkeys + selected-track uploads** — Settings > Hotkeys accepts middle mouse,
     Mouse4, and Mouse5 when combined with Ctrl/Alt/Shift, in addition to F1-F11/F13-F24.
     Keyboard F-key shortcuts still use Tauri's OS global-shortcut registration plus the
     low-level fallback; mouse-button shortcuts are hook-only through an on-demand Windows
     low-level mouse hook. The rail now shows the active Save Replay hotkey below RAM. Single-track
     and muted cloud uploads use lightweight selected-track remuxing; multi-track cloud/share
     exports now use native Opus mixing so external players hear one normal audio stream.
32. **Library multi-select + bulk actions** — the local gallery supports selecting multiple
     clips and acting on them in bulk. A filter-toolbar `#gallery-select-toggle` button labeled
     `Select multiple` flips the whole grid into selectable mode where clicking a tile toggles
     selection instead of opening it; the normal per-card trash affordance is hidden while this
     mode is active so selection and one-off deletion do not compete. A `#gallery-bulk-bar` appears
     inside the filter toolbar with `Select all` / `Clear` / `Delete` / `Cancel` and a live count.
     `Delete` runs the new
     `delete_clips` Tauri command (one round trip, validates every path up front via
     `validate_clip_path`, deletes mp4 + `markers.json` sidecar + cached poster, returns a
     `DeletedClipsReport { deleted, failed }` so partial success is surfaced rather than swallowed).
     `Esc` clears the selection then exits select mode; `Ctrl+A`
     (in select mode) selects all visible. Selection is keyed on `clip.path` (survives
     filter/sort/group/re-render), is **local-only** — the Cloud tab hides the Select toggle and
     clears/exits selection on entry. Backend work is
     split into a testable `delete_clips_impl` (no `tauri::State`) so the partial-success +
     sidecar/poster cleanup behavior is covered by a unit test; `tests/ui_contract.rs` gains
     `gallery_supports_multi_select_bulk_actions`.
33. **First-party supported game presentation** — the installable plugin direction was replaced
     with built-in supported game profiles. League remains the first profile, with declarative
     presentation data for marker styling, gallery cards, a playback-synced, pull-tab-collapsible
     right-side event rail, and a bottom metadata strip. Event ingestion stays core-owned behind
     the built-in `league_live_client` capability; game integration updates ship with normal
     Clipline releases instead of external plugin zips or Settings-driven package installs.
     `EventKind`, `GameId`, `is_review_event()`, and `is_timeline_marker()` remain core-owned:
     profiles style the closed marker vocabulary but cannot add event kinds or change persistence
     policy. The review player
     threads presentation into pure `player-core.js` marker helpers and `main.js` renders
     profile-driven gallery summaries, marker styling, the event rail, and metadata. League's Live
     Client summary keeps optional participant/team roster data so the event rail can render
     kill-feed-style actor/victim champion portraits from Data Dragon, actor/objective rows for
     turret/dragon/baron events, blue/red row treatment, restored first-party timeline marker
     icons, and a separate event-rail icon map using first-party kill/death silhouettes plus
     CommunityDragon objective icons. Gallery cards use the profile `gallery.card` policy for title
     and icon behavior; League keeps full-session cards titled by K/D/A plus CS/min when fresh
     sidecars have creep-score data, while replacing the generic League logo with the local
     champion portrait. League's metadata strip resolves the local champion portrait through the
     Riot Data Dragon champion-square provider, renders summoner spells beside the portrait, shows
     value-first K/D/A plus ratio, and appends a compact item-build row from fresh Live Client
     sidecar data; older clips fall back to whatever summary fields they already have. Settings >
     Games remains backend-driven for supported game rows but no longer exposes check/update/
     reinstall/reset package actions.
34. **osu! play-block foundation** — the desktop side now has a first-party `osu!` supported-game
     profile (`osu!.exe`, full-session focused), an Account/Plays settings dialog that plainly
     collects a user-provided osu! OAuth app Client ID, Client Secret, and user id/username, plus
     a question-mark setup guide that opens a local walkthrough. The client secret is stored in
     Windows Credential Manager, not `settings.json`; the desktop uses the client-credentials
     grant directly and sends `x-api-version: 20220705` when fetching recent scores so failed plays
     have real ids and `ended_at`. `ClipMarkers.plays` sidecars support interval play blocks.
     Full-session saves from osu!-tagged sessions write durable
     `.osu-enrichment.json` pending records; startup/library refresh retries are idempotent, and
     storage/delete cleanup tracks those pending sidecars with marker/poster files. The pure
     mapper accepts normalized osu! scores, keeps fails, requires `ended_at`, prefers
     `started_at`, derives estimated starts from beatmap length with DT/HT adjustment, clamps
     derived failed starts against the previous play, dedupes score ids, applies UTC/skew
     overlap, and reports when the 500-score fetch ceiling may leave plays missing.
     The review UI can render osu! intervals as timeline blocks, a right-side "Set plays" rail,
     hover/focus details, seek/highlight behavior, and osu! gallery summaries. A real spike
     confirmed client credentials with `public` scope can fetch Dain's recent osu!standard scores,
     including submitted failed plays, so there is no Clipline Cloud broker dependency.
35. **Reliability and playback hardening** — Full-session finalization now retains non-empty
    `.mp4.recording` files for startup recovery when writer finalization or the final rename fails.
    Settings changes plan recorder options without taking the active command sender and commit the
    restart only after persistence/tray/hook work succeeds. Cloud-library loads are account-scoped
    and generation-guarded, forced refreshes supersede in-flight requests, renamed clips carry and
    rewrite pending osu! enrichment, and all deletion/quota paths include markers, clip metadata,
    pending enrichment, and posters. Finalized MP4s switch `mvhd`/`tkhd`/`mdhd` to version 1 above
    `u32::MAX`, with `u128` duration rescaling. Multi-audio preview swaps resolve the playhead after
    generation completes, consume the latest queued seek, and rapid relative seeks accumulate.

Verification (2026-07-09): formatting, workspace Clippy, and fresh-cache Clippy for the three
changed crates passed. The first non-CI workspace test run had one transient real-clock device-test
failure; its exact rerun, a subsequent complete non-CI workspace rerun, and the CI-mode full
workspace test run passed. App launch and manual playback verification are deferred until this
branch is integrated.

> Claude handoff: the library clip-icon/labeling thread was paused at the user's request. If you
> resume it, the user wants no monitor/desktop icon and no tiny checkbox/corner badge. The desired
> shape is a full-size clapper icon on the left, only for videos that are actually user-created
> clips, likely after finishing a clearer labeling model.

Recent fixes (2026-07-06):
- Nightly 0.1.33 contains the profile-category review filter work from PR #80 and the library
  launch-surface fixes from PR #81. The previous public nightly metadata was 0.1.32, so the app
  and Tauri package versions were bumped to 0.1.33 for updater delivery. Review timeline and match
  event filters now key off profile-declared marker categories instead of League-only kind names;
  `InhibKilled` appears under Structures and `FirstBlood` is no longer double-counted as a kill.
  Library badges keep SESSION/TRIM/CLOUD text optically centered, fresh installs bundle the LGPL
  FFmpeg resource used for gallery posters, and the launch-time update dialog is draggable while
  leaving its action buttons clickable.

Recent fixes (2026-07-04):
- Settings > Recording now has an Advanced toggle for exact recording overrides. When enabled,
  `advanced_recording` supplies custom max output bounds (aspect-preserving, never stretching),
  exact bitrate Mbps, and exact FPS to the recorder while the normal preset controls remain the
  default path. Video-quality summaries now include the preset bitrate (for example,
  `Sharp quality - more detail. 24 Mbps.`), and the disk replay estimate follows the exact
  bitrate when Advanced is enabled.
  Verified with focused settings/UI/player-core tests, `cargo test --workspace`, and
  `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.

Recent fixes (2026-07-03):
- Settings now opens as a popup over the current Library/Review view instead of replacing the
  main pane. Unsaved edits change `Close` to `Discard Changes`; the first discard attempt
  shakes the popup, shows `Careful--your changes aren't saved.` in red beside `Discard Changes`,
  and makes `Save Settings` glow. A second discard button press closes and restores the last
  saved settings. Backdrop clicks close only when the form is clean; with unsaved edits they
  warn/shake/glow repeatedly until the user presses `Save Settings` or `Discard Changes`.
  Rows with unsaved changes now get a blue glow, and tabs containing changed rows show a pip;
  indicators clear when edits are saved, discarded, or reverted.
  Verified with `cargo test --workspace` and
  `cargo clean -p clipline-app; cargo clippy --workspace --all-targets -- -D warnings`.

Recent fixes (2026-07-02):
- Nightly 0.1.28 contains the custom game detection workflow and review follow-ups from PRs
  #72 and #73. The previous public nightly metadata was 0.1.27, so the app and Tauri package
  versions were bumped to 0.1.28 for updater delivery. Custom games can now be added from a
  Steam-based detected-games modal with checkbox selection, the custom games list is compact and
  scroll-contained, and visible non-game windows are no longer added as standalone detection
  results.
- Nightly 0.1.27 contains the osu! play-block polish and CI review fixes from PR #71. The
  previous public nightly metadata was 0.1.26, so the app and Tauri package versions were bumped
  to 0.1.27 for updater delivery. osu! timeline bars now handle overlapping intervals cleanly,
  incomplete plays use their purple treatment, exported play clips keep the song title without
  intrusive marker metadata, account settings preserve saved API credentials, and the cross-platform
  UI contract tests declare their serde_json dependency explicitly.
- Nightly 0.1.26 contains the gallery hover/enrichment refresh-loop hotfix from PR #70. The
  previous public nightly metadata was 0.1.25, so the app and Tauri package versions were bumped
  to 0.1.26 for updater delivery. Library card hover no longer flickers from repeated refreshes,
  and osu! pending enrichment only emits a UI refresh when visible play metadata changed.
- Nightly 0.1.25 contains the osu! play-block release from PR #69. osu! is now a real
  supported-game profile with stable/cutting-edge detection, title-change play timing, optional
  direct API enrichment, Set plays metadata cards, interval blocks, and right-click play export
  without marker metadata in the exported clip.
- The osu! profile now detects the stable idle title `osu!`, stable map titles such as
  `osu!  - ginkiha - EOS [Lycoris]`, and cutting-edge build titles such as
  `osu!cuttingedge b20260624`, while explicitly rejecting updater-like titles from `osu!.exe`.
  osu!-tagged full sessions shorter than ten seconds are discarded as boot/update transients.
  Its empty Set plays rail copy now points users to the osu! API settings credentials instead of
  implying enrichment completed with no submitted plays.
- Added the osu! play-block implementation plan at
  `docs/superpowers/plans/2026-06-30-osu-play-blocks.md`, plus the desktop schema/UI/enrichment
  scaffolding and reusable API spike script. The shipped auth path is direct desktop
  client-credentials with a local setup guide, not the earlier Cloud broker/proxy.
- Supported-game rows now persist a nested `review` settings block. Each supported row has a
  Settings button that opens a grouped tabbed dialog: General controls Replays only vs Full session
  and whether to show League match details, Match events filters the right-side rail by your events,
  team fights, and map events, and Timeline markers filters your markers vs map markers. Fresh
  recordings keep broader review events (`is_review_event`) in marker sidecars so those filters can
  show ally/enemy events; older recordings only contain whatever marker data existed when they were
  captured.
- League local-player assists now normalize as `ChampionAssist`, survive the timeline-marker
  filter, and render with the new assist icon/category; the refreshed sword kill icon is used by
  both timeline markers and the right-side match events rail.
- Nightly 0.1.24 is a hotfix for the review timeline action row and League minion turret-kill
  presentation. The previous public nightly metadata was 0.1.23, so the app and Tauri package
  versions were bumped to 0.1.24 for updater eligibility.
- The review player's snip action now lives as an icon-only control at the far right of the
  below-timeline metadata row instead of taking its own row or appearing inside the timeline.
- League event rail rows using `actor_event` layout now map non-participant minion actor ids
  like `Minion_T200...` to CommunityDragon minion portraits, so minion turret kills render as a
  compact icon row instead of exposing the raw minion id text.
- Legacy/no-sidecar multi-audio MP4s now infer their audio track list from the finalized MP4 tables
  and use the same native preview mixer/upload selection paths as fresh split-audio clips. The
  inferred metadata is playback-only, so clip duration still comes only from real sidecar markers.
- The review player no longer has a session-wide "audio preview unavailable" latch; failed preview
  generation falls back for that attempt without blocking later multi-track preview retries.

Recent fixes (2026-06-29):
- Nightly 0.1.22 is a hotfix for local review playback of output+mic clips. The previous
  public nightly metadata was 0.1.21, so the app and Tauri package versions were bumped to
  0.1.22 for updater eligibility.
- Local review audio previews now use the native `clipline-mp4` Opus mixer before falling back
  to FFmpeg, so Clipline-authored multi-track output+mic recordings play back as one audible
  stream in WebView2 even when external FFmpeg is missing.
- Nightly 0.1.21 contains the simple timeline editor from PR #66. The previous public nightly
  metadata was 0.1.20, so the app and Tauri package versions were bumped to 0.1.21 for updater
  eligibility.
- The review deck now defaults to a simple Outplayed-style timeline: whole-clip browse view first,
  a scissors button enters local trim mode around the playhead, and `Create Clip` uses the existing
  keyframe-aligned export path. The previous navigator/zoom/snap editor is still available via the
  General setting `Legacy timeline editor` (`legacy_timeline_editor` in settings JSON). The simple
  timeline now keeps the scissors control above the track, layers event markers on the timeline band,
  and attaches a denser time ruler below it.
- Nightly 0.1.20 contains the League replay playback performance fix from PR #65. The previous
  public nightly metadata was 0.1.19, so the app and Tauri package versions were bumped to
  0.1.20 for updater eligibility.
- League review playback now avoids recomputing the event rail, marker metadata, and overlay
  digest work on every video time tick. The player throttles overlay detail refreshes while the
  video is running and keeps the event rail's active-row updates on a lighter schedule, reducing
  the frame stutter observed after the richer League presentation shipped.
- Nightly 0.1.19 contains the first-party supported game profile pivot and League presentation
  upgrade from PR #62. The previous public nightly metadata was 0.1.18, so the app and Tauri
  package versions were bumped to 0.1.19 for updater eligibility.
- League clips now have built-in supported-game presentation data for marker styling, gallery
  cards, a playback-synced right-side event rail, and richer bottom metadata driven by the
  first-party profile. The old standalone installable plugin package path is intentionally not
  part of this release; game presentation updates now ship through normal Clipline nightlies.

Recent fixes (2026-06-27):
- Nightly 0.1.18 contains the default multitrack playback fix and gallery thumbnail hardening
  from PR #63. The previous public nightly metadata was 0.1.17, so the app and Tauri package
  versions were bumped to 0.1.18 for updater eligibility.
- Review playback now mixes default output+mic multi-track captures for WebView2/share targets
  that only play the first audio stream, but falls back to source playback without a persistent
  error when ffmpeg audio mixing is unavailable. Local poster failures are cached for the app
  session and stay on the gradient placeholder instead of using per-card video elements that can
  keep Windows file handles open.
- Nightly 0.1.17 contains the local clip-library multi-select/bulk-delete workflow and the
  replay-audio fixes from PR #61. The previous public nightly metadata was 0.1.16, so the
  app and Tauri package versions were bumped to 0.1.17 for updater eligibility.
- Replay muxing now avoids carrying non-zero Opus pre-skip into freshly cut replay clips and
  selects the intended WASAPI loopback process tree, fixing the start-of-clip audio burst and
  the Steam-track tunnel/phase artifact observed in newly recorded clips.
- Nightly 0.1.16 contains the memory/duplicate-instance guard, close-to-tray playback suspension,
  settings-draft preservation, replay Opus pre-skip fix, and rustfmt drift cleanup. The previous
  public nightly metadata was 0.1.15, so the app and Tauri package versions were bumped to 0.1.16
  for updater eligibility.
- Close-to-tray now emits a frontend playback-suspend event before hiding the WebView, so review
  audio/video and pending preview work stop instead of continuing behind the tray session.
- Settings now keep an explicit unsaved draft while the settings page is open. Tab switches and
  async device/display/encoder refreshes read from that draft, so saving at the end preserves edits
  made across multiple settings tabs.
- Replay clips cut from the middle of an Opus stream now write audio tracks with zero `dOps`
  pre-skip, avoiding the tiny start-of-clip audio drop that only belongs at the original stream
  beginning.
- Runtime memory/duplicate-instance guard: Task Manager reports of many Clipline rows were partly
  WebView2 child process labeling, but duplicate top-level `clipline-app.exe` processes were also
  allowed. The Tauri shell now registers `tauri-plugin-single-instance` before autostart so normal
  duplicate launches reveal the existing window and `--autostart` duplicates stay quiet. The
  recorder also byte-budgets the pending GOP before ring insertion (capped at 64 MiB), drops
  leading non-keyframes until the first keyframe, and errors clearly if an encoder stops producing
  keyframes instead of accumulating packets indefinitely. Verified with focused `ui_contract` and
  `pipeline` regressions, `cargo test --workspace`, fresh-cache clippy, and a debug runtime
  duplicate-launch probe.

Recent fixes (2026-06-25):
- Nightly 0.1.15 contains the Cloud library tab/profile rail work, relaxed hotkey rules, and the
  PR #53 review follow-ups below. The previous public nightly metadata was 0.1.14, so the app and
  Tauri package versions were bumped to 0.1.15 for updater eligibility.
- Connected cloud identity in the rail: when `settings.cloud` has a stored credential target/user,
  the bottom-left rail shows a compact profile button above Settings. It refreshes the account from
  `/api/v1/auth/me`, prefers `display_name` over username, fetches `GET /api/v1/me/avatar` with the
  stored bearer token via the native `cloud_user_avatar` command, and opens the user's cloud profile
  at `/u/{username}`. A small in-process ETag cache handles avatar 304 responses; 404 or fetch errors
  keep an initials fallback and disconnect hides the rail identity entirely.
- Library cloud source tab: the Library header now has Local/Cloud tabs. The desktop pins
  `clipline-cloud-api` to Clipline Cloud `v1.2.18` and uses `CloudClient::list_clips` to fetch the
  authoritative server library (`GET /api/v1/clips`, paged newest-first). Cloud cards still merge
  local upload records by `client_clip_id` so they can show whether a local copy is present, and
  fall back to persisted `settings.cloud.uploads` rows while the server list is unavailable. Rows
  with a matching local file now render as normal playable local clip cards. Cloud-only rows fetch
  authenticated thumbnails and media through native commands, cache them under
  `%APPDATA%\Clipline\cloud-cache`, and play the cached MP4 through the existing review player;
  `Open page` still opens the owned cloud page externally. PR #53 review follow-up: disconnected
  Cloud tab rendering no longer recurses, fallback upload rows keep `remote_clip_id` so cloud-only
  history can play in-app, thumbnails lazy-load through the shared poster observer, transient list
  errors stay visible without latching the tab permanently loaded, cloud-cache files are
  account-namespaced/pruned/bounded by size, and cloud-only review playback hides local-file
  actions while rerouting the header cloud button to copy the cloud link. The Cloud list command
  still fetches every page before first render; convert it to first-page render + lazy pagination if
  large cloud libraries become sluggish.
- Recorder startup display recovery: startup primary-monitor capture now resolves the primary
  display through the same `EnumDisplayMonitors` path used by Settings instead of
  `MonitorFromPoint(0,0)`, which could bind to a ghost/wrong monitor on some Windows layouts.
  Display-region capture also recovers from a missing saved display id or stale region geometry by
  warning the user and falling back to the full current primary display when the saved display is
  gone. If the saved display still exists but the region only partially fits, the crop clamps to
  the visible part instead of silently recording the whole display. Full-display region selections
  are recognized by display size and re-based to the current monitor origin so Windows virtual
  desktop coordinate churn across reboot does not require opening Settings and saving again.
- Share/export audio compatibility follow-up: the 0.1.12/0.1.14 remux-only upload behavior could
  hand cloud/Discord a multi-audio-track MP4 where only the first stream was played, producing
  silent uploads or missing mic audio. Cloud uploads now replace two-or-more selected audio tracks
  with one native mixed Opus track while stream-copying video, and clipboard copy uses the same
  selected-audio compatibility export under `%APPDATA%\Clipline\share-exports` before setting
  CF_HDROP. This is native `shiguredo_opus` decode/mix/re-encode inside `clipline-mp4`; users do not
  need FFmpeg installed for multi-track upload/share audio. The mixer preserves the source Opus
  pre-skip, averages overlapping tracks to avoid hard clipping, and streams slot-by-slot instead of
  buffering all decoded PCM. Share-preview/export cache writes use unique sibling temp files and
  prune orphaned `.mp4.tmp` files.
- WebView2 compatibility follow-up for the Windows 10 tester whose Edge/WebView2 registry state
  was missing: Nightly 0.1.14 switches the normal NSIS installer from Tauri's WebView2
  `offlineInstaller` to the small embedded Evergreen bootstrapper, while keeping
  `minimumWebview2Version = 120.0.2210.55`. Fresh installs and updates can now fetch/repair the
  runtime from Microsoft during install instead of carrying the large offline runtime in every
  Clipline installer. This is not an air-gapped compatibility claim: offline or Microsoft-blocked
  machines may still need the WebView2 Runtime installed manually.
- The app now has a native already-broken-install recovery signal. `main.js` invokes
  `frontend_ready` once JavaScript boots and IPC works; the Rust shell logs `frontend_ready
  received`. When `open_main_window` reveals the UI, it also probes `is_visible()` explicitly and
  classifies Tauri's typed `Runtime(FailedToReceiveMessage)` as a dead WebView2 signal. If that
  getter probe fails or the frontend-ready watchdog expires, Clipline shows one native `rfd`
  repair dialog per process from a worker thread. This matters because a dead WebView2 frontend
  cannot trigger the in-app updater; already-broken users need reinstall/manual WebView2 repair.

Recent fixes (2026-06-24):
- Windows 10 follow-up from Nate's 0.1.12 logs: the recovery-window build also produced
  immediate `failed to receive message from webview` state calls, while Windows 11 works
  normally. Treat this as WebView2/runtime creation trouble, not a hidden-window bug. Nightly
  0.1.13 removed the `main-recovery-*` churn, kept revealing the existing `main` handle when
  getters fail, logged Microsoft Edge WebView2 runtime registry `pv` values at startup, and set
  `minimumWebview2Version = 120.0.2210.55` so Windows 10 installs repair/update stale runtimes.
- Published Nightly 0.1.12 with the mouse-hotkey, selected-audio-track upload remux, release
  diagnostics, and dead-window recovery work from PR #51.
- Added release-build diagnostics for the tray/open-window path. Clipline now appends
  single-line entries to `%APPDATA%\Clipline\clipline.log`, including startup args,
  tray menu/icon events, close-to-tray handling, window event summaries, WebView labels,
  and before/after window state around `Open Clipline` (`visible`, `minimized`, `focused`,
  position, and size). The log rotates to `clipline.old.log` after 1 MiB.
- Tray close now hides the app window instead of destroying it. A destroyed Tauri window can leave
  a `main` webview label behind whose state calls fail with `failed to receive message from
  webview`; 0.1.12 briefly tried recovery labels, but Windows 10 logs showed new recovery
  webviews failing the same way, so the recovery path was removed again in favor of WebView2
  runtime diagnostics and installer enforcement.
- Save Replay hotkeys now support middle mouse, Mouse4, and Mouse5 when combined with
  Ctrl/Alt/Shift. Mouse hotkeys skip the OS global-shortcut registration path and are handled by
  an on-demand low-level mouse hook; switching between keyboard and mouse hotkeys
  unregisters/registers only the keyboard shortcut side. The rail shows the current save hotkey
  below RAM.
- Cloud upload briefly remuxed explicit selected audio tracks instead of mixing multiple selections
  through FFmpeg, avoiding the old "ffmpeg is not available for audio track mixing" failure but
  exposing first-audio-stream playback problems in external players. The 2026-06-25 native-mix
  follow-up above supersedes that behavior for multi-track selections.

Recent fixes (2026-06-22):
- Tray "Open Clipline" now uses the same reveal path as a normal foreground launch:
  show the hidden WebView window, restore it if it is minimized, then focus it. This fixes
  tray-only sessions where recording/capture kept running but the interface did not come
  back from the tray.
- Startup now treats OS global-hotkey registration as best-effort. If `Alt+F10`
  is already owned by another recorder/overlay, Clipline continues launching,
  keeps the tray/menu path available, and still installs the low-level in-game
  hotkey fallback instead of aborting during Tauri setup with no visible UI.
  Settings rebinds now skip unregistering stale, never-registered shortcuts and
  retry an unchanged missing shortcut without blocking unrelated settings saves.
- Opening a cloud-uploaded clip now rechecks its remote Clipline Cloud state in the background:
  visibility/link changes refresh the local upload record, finalized remote deletions clear the
  local cloud badge/link, and temporary 404s for `uploaded_processing` records keep the local
  processing record.
- Cloud uploads briefly mixed multiple selected audio tracks into one Opus stream, this was
  replaced on 2026-06-24 with selected-track remuxing for every explicit upload selection, and the
  2026-06-25 native-mix follow-up restored single-stream multi-track uploads without requiring
  FFmpeg.
- Debug/Cargo builds now keep Windows startup registration disabled and clear stale debug Run-key
  entries on launch/status checks; installed release builds keep normal startup behavior.

Recent fixes (2026-06-21):
- Bug-scan app reliability slice: recorder restarts now build replacement service options before
  dropping the old command sender, settings saves go through a synced sibling temp file and atomic
  replace, cloud ready-poll timeouts preserve an `uploaded_processing` record with its remote link
  instead of stuck `processing`, cloud auto-delete removes poster sidecars, disk replay cache/media
  overlap checks are case-insensitive on Windows, split-output clips apply the default selected-track
  preview on open, and opening a new clip clears the previous playhead RAF/pending seek.
- Split-audio review/upload semantics: when per-process output tracks exist, the "Output Audio"
  checklist row is a master toggle for those process output tracks, not an extra mixed track to
  include alongside them. The mixed Output Audio stream remains in the file as a fallback/safety
  track, but selected previews omit it while process tracks are active to avoid doubled audio.
  Exact all-physical-track preview requests return the original clip path instead of generating a
  mixed preview.

Recent fixes (2026-06-19):
- Library rows now keep full title/context text visible, then fade the right edge on hover/focus
  to reveal a borderless trash affordance. League clip metadata intentionally wraps onto its own
  line, and the death skull marker is mask-scaled to visually match kill markers.
- Deleting a clip updates the local library cache and storage summary instead of doing a full app
  refresh, avoiding the visible lag spike after delete.
- Custom game detection treats saved process path/exe identity as authoritative. Legacy
  title-only custom rules ignore browser processes, so YouTube tabs with a game title do not start
  game recording or trigger save-on-return behavior.
- The native WebView/Chromium context menu is suppressed. Library rows own a small right-click
  menu with Upload, Rename, Rename file, and Delete actions.
- Library rows and the review header rename clips by saving a metadata-backed display title without
  moving the MP4. The secondary Rename file action still validates Windows-safe MP4 names, moves
  marker/poster/metadata sidecars with the source file, preserves the clip kind, and keeps matching
  cloud upload records pointed at the new local path.
- Upload buttons now open an in-app dialog for title, description, and visibility before upload.
  Nonblank descriptions are trimmed and sent on `POST /api/v1/uploads`; blank descriptions are
  omitted. New cloud uploads no longer include deprecated marker payloads in the create request.
- Rename/export no longer run heavy filesystem/media work on the UI path. Rename first tries to
  move the file without unloading the player, only releasing the video handle on a Windows lock
  retry; export returns enough metadata for the UI to insert the new clip row locally instead of
  rescanning every clip.
- Startup avoids the old library/probe burst: `list_clips` and `storage_status` run on the blocking
  pool, library listing uses marker-sidecar duration instead of reading whole MP4s, and display /
  audio / encoder probes are deferred until after first paint or Settings opens. Plain clips without
  a marker sidecar may have unknown duration in the library list; the UI now omits that value rather
  than showing `?`.
- Audio splitting v1 records output audio as per-process MP4 audio tracks when Windows process
  loopback is available, keeps microphone as a separate track, carries track labels in sidecars,
  shows review/upload checklists, and remuxes only selected tracks for cloud upload. It falls back
  to a mixed Output Audio track if no process tracks start or the experimental Capture setting is
  turned off; the setting defaults off. Duplicate child sessions from apps like Discord are grouped
  by same-executable root process before capture. The Windows process-loopback path was fixed after reproducing
  `STATUS_HEAP_CORRUPTION`: keep the activation payload as an owned
  `VT_BLOB`, keep it alive until `GetActivateResult`, and make the completion handler agile.
- Review audio-track checkboxes now affect playback as well as upload: WebView-native track toggles
  are used when available, otherwise Clipline stream-copies a temporary selected-audio preview MP4
  under `%APPDATA%\Clipline\audio-previews` and reloads the player at the same timestamp.
- PR review follow-ups: opening a multi-track clip no longer eagerly creates a full-length audio
  preview; preview generation starts only after the user changes track selection. Multi-track
  preview mixing now surfaces FFmpeg failures instead of falling through to an unmixed MP4, and
  the preview cache key was bumped to avoid reusing old fallback artifacts. If some process-loopback
  tracks start but others fail, Clipline appends the mixed Output Audio fallback so game/system
  audio is still preserved. Cloud upload records now supersede older records for the same clip
  path, so retrying with a different audio-track selection does not leave stale failed state in
  the library.
- Review playback now treats any source MP4 with more than one audio track as needing the selected
  audio preview/mix, even when every track is selected. This keeps default output+mic captures
  audible in WebView2 and common share targets that only play the first track; if ffmpeg-based
  mixing is unavailable, the app falls back to source playback without pinning a persistent error.
  Local gallery poster failures are cached for the app session and stay on the gradient placeholder
  instead of attaching per-card video elements that can hold Windows file locks.
- Review audio previews now try the native `clipline-mp4` Opus mixer before FFmpeg, so
  Clipline-authored output+mic clips get a one-stream local preview even when external FFmpeg is
  missing. The FFmpeg mixer remains a fallback for legacy/non-Opus files the native mixer cannot
  parse.

Run it: `cargo run -p clipline-app` (settings persist under `%APPDATA%\Clipline\settings.json`;
options still override startup behavior: `--window <title substring>` to capture one window
instead of the primary monitor, `--lol-url <url>` to point the marker poller at a mock, and
`--disk-quota-gb <n>` to override the saved quota for that launch). The media folder is now a
saved Storage setting; changing it affects future library scans, saves, exports, and quota checks.
Useful examples: `record_smoke -- --seconds 5 --window <w> --audio` (full pipeline + sync
report + ffprobe), `wgc_smoke` (capture only). Everything is verified live on this machine —
real clips with matching A/V durations, real marker sidecars, real in-app playback.

| Crate | What it does | Verified by |
|---|---|---|
| `clipline-events` | Event schema (ddoc §5), game-clock→recording anchor math, `MarkerLog`/`ClipMarkers` sidecars | unit tests |
| `clipline-lol` | League Live Client adapter: client, dedupe, normalization, `poll_once` | httpmock integration + `markers_e2e` |
| `clipline-buffer` | Replay ring of GOP segments (video + N audio tracks), byte eviction, `save_window` smart mode | unit tests |
| `clipline-storage` | Saved-clip inventory, sidecar-aware size accounting, oldest-first quota GC with protected fresh saves | unit tests |
| `clipline-mp4` | Hybrid MP4 muxer (frag→finalized in place), **codec-aware** (H.264/HEVC/AV1: avc1/hvc1/av01 + avcC/hvcC/av1C), Rec.709 limited `colr` metadata, multi-track + Opus, box walker, `movie_duration_s`, codec-agnostic keyframe-aligned stream-copy trim | ffprobe + unit tests |
| `clipline-capture` | Traits + mocks + `Recorder` (steppable, save-while-recording) + **all real Windows engines** under `src/windows/` (`wgc`, `mft`, `nv12`, `wasapi`, `mft_probe`, `d3d11`, `window`) + the **FFmpeg subprocess encoder** (`ffmpeg`, `ffmpeg_encoder`, `framing`) + explicit SDR Rec.709 limited-range conversion/encoder metadata + neutral `annexb`/`hevc`/`av1`/`opus`/`pcm`/`clock`/`avsync`/`probe`; WASAPI covers selectable mixed output loopback, per-process output loopback, mic capture, mic level testing, PCM decode, and resampling to 48 kHz; window helpers enumerate visible HWND/process metadata for custom game detection | mocks on CI; CI-skipped device + ffmpeg tests run real on the dev machine |
| `apps/clipline-app` | Tauri 2 shell: service thread, configurable hotkey, tray, status/library/settings plus the first-party review player; Settings > Games persists custom game rules and auto-switches capture to detected game windows | live e2e (screenshots in the session logs) + `player_core` (Boa) + `ui_contract` |

## Machine setup (already done on this machine; for a fresh clone elsewhere)

1. **Git identity** (repo-local, doesn't travel): `git config user.email "dain98@gmail.com"`,
   `git config user.name "Dain"` — commits are authored by the personal account.
2. **Remote/auth:** repo is `https://github.com/dain98/clipline.git` over **HTTPS** with gh as
   credential helper (`gh auth setup-git`, account `dain98`). Don't switch to SSH — the
   machine's agent key belongs to a different GitHub account.
3. **Rust** stable + clippy. `cargo test --workspace` must be green before starting.
4. **ffmpeg/ffprobe** (winget `Gyan.FFmpeg`) — the ffprobe e2e tests self-skip without it.
   On this machine the binaries live under
   `%LOCALAPPDATA%\Microsoft\WinGet\Packages\Gyan.FFmpeg_...\ffmpeg-8.1.1-full_build\bin`
   (fresh shells get them on PATH; long-lived shells may need the full path).

## Development conventions (unchanged since day one — keep them)

- **Plan-driven TDD.** Each milestone gets `docs/superpowers/plans/YYYY-MM-DD-<name>.md` with
  complete code and bite-sized steps; execute strictly failing-test-first. Plans are committed
  before execution; checkboxes stay unticked (repo convention).
- **Commits:** conventional style (`feat(capture): …`), one logical change, trailer
  `Co-Authored-By: Claude Fable 5 <noreply@anthropic.com>` when Claude authors.
- **Quality gates per milestone:** workspace tests green, `cargo clippy --workspace
  --all-targets` zero warnings, push, **CI green on ubuntu + windows**, handoff updated.
- **Platform discipline:** neutral logic stays neutral (testable on both CI OSes); Windows
  code behind `#[cfg(windows)]`; trait changes happen neutral-side first with tests; all
  `unsafe` confined to `windows/` modules behind safe wrappers.

## Sharp edges (each of these cost real debugging time — read before touching)

**CI / testing**
- Device tests (WGC, MFT, WASAPI, real-clock sync) are **hard-skipped under `CI`**:
  windows-2025 runners report `IsSupported()==true` for WGC then access-violate inside the
  capture component; they have no hardware encoder or audio endpoint. Local runs exercise
  them for real — the dev machine (RX 6700 XT, 5120x1440 primary) is the test rig.
- CI clippy can fail on lints a **warm local cache hides** — `cargo clean -p <crate>` before
  trusting a local clippy pass on changed crates.
- `clipline-app` keeps ubuntu CI webkit-free by gating *all* Tauri deps under
  `[target.'cfg(windows)'.dependencies]` with a stub `main` elsewhere; `build.rs` gates
  `tauri_build::build()` on `CARGO_CFG_WINDOWS`.

**Media pipeline**
- `clipline-mp4` wants **4-byte length-prefixed NALs**; MFTs emit Annex B — `annexb.rs`
  converts (and strips AUD/SPS/PPS). B-frames must stay **disabled** (no ctts in the muxer).
- **Async audio previews replace the video source:** never restore a playhead captured before the
  preview await. Resolve and consume `pendingSeek` immediately before `video.src` changes, and base
  repeated relative seeks on the queued target rather than stale `video.currentTime`.
- **Long finalized MP4s need version-1 duration boxes:** `mvhd`, `tkhd`, and each `mdhd` must switch
  independently when its duration exceeds `u32::MAX`; use a `u128` intermediate when rescaling.
- MP4 sample tables keep encoded media contiguous, while per-track presentation gaps are explicit:
  fragments carry absolute `tfdt` values and finalized tracks use `elst` empty/media runs. The
  720 kHz movie clock exactly covers the 90 kHz video and 48 kHz Opus clocks. Video durations are
  re-derived from capture stamps and quantized by cumulative endpoints; each audio segment retains
  its first packet PTS. Audio before the first video packet remains engine-init lead-in and is
  dropped.
- WASAPI loopback requires a **48 kHz float mix format** (resampler is a follow-up); loopback
  goes quiet when nothing renders — that's why the gap fill exists.
- One D3D device and one `RelativeClock` must be shared across capture/encode/audio —
  the constructors force it (`WgcCapture::new_clock()`, `*_on(device, …, clock)`).
- H.264 hardware encoders cap near 4096 wide; the 5120-wide monitor scales to ≤2560
  (`even_dimensions` + scale in service/smokes).
- SDR color is explicit end-to-end: WGC BGRA is treated as full-range RGB Rec.709, the D3D11
  video processor outputs limited-range NV12 Rec.709, MFT/FFmpeg are given matching metadata,
  and MP4 sample entries write `colr`/`nclx`. If recordings look dark or oversaturated again,
  check this path before assuming a blue-light filter or player issue. HDR capture/display
  management remains separate future work.

**FFmpeg encoder tier (milestone 23)**
- It's a **subprocess**, never linked. `FfmpegVideoEncoder` spawns `ffmpeg.exe`; killing the
  recorder drops the child (Drop closes stdin + joins the reader). CI has no bundled ffmpeg, so
  `ffmpeg::probe()` returns empty and the live encoder test (`tests/ffmpeg_encode.rs`) self-skips;
  everything stays MFT-only there. The neutral bits (probe parsing, `framing.rs`, codec boxes)
  are fully unit-tested on both CI OSes.
- Ship the pinned **lgpl-shared** BtbN archive through `scripts/stage-ffmpeg-resource.ps1`; it has
  SVT-AV1 + GPU encoders but **no libx264/libx265**, so no software H.264/HEVC. The script verifies
  archive and per-file hashes, stages only the manifest allowlist into
  `apps/clipline-app/ffmpeg/`, and preserves license/provenance in the installer resource. The search
  order (`CLIPLINE_FFMPEG` override → bundled resource → exe dir → `%APPDATA%\Clipline\ffmpeg` →
  PATH) means the packaged LGPL build wins over any GPL PATH ffmpeg. Attribution:
  `THIRD-PARTY-NOTICES.md`.
- AMF **rejects tiny resolutions** (`Init() failed with error 5` at 128×72) — the probe
  test-encodes at 640×360. SVT-AV1 **errors on `-maxrate`/`-bufsize`** (exit -22): CBR capping is
  hardware-only; SVT-AV1 gets `-b:v` + `-preset 8` (VBR-ish; the ring evicts by bytes anyway).
- Access-unit framing recognizes first-slice and AUD boundaries so multi-slice H.264/HEVC pictures
  remain one sample; keyframes come from IDR/IRAP NALs. AV1 keyframe state comes from the encoded
  frame header rather than output position. Input/output timestamp cardinality is strict for every
  codec.
- `EncoderBackend::MfSoftware` uses `SoftwareMftH264Encoder`, which intentionally selects only the
  inbox Microsoft synchronous H.264 MFT. It has CPU NV12 input and no D3D manager; third-party
  synchronous transforms are not advertised under this backend. Its real integration test can
  skip on Windows Server images where the optional inbox encoder is absent, so keep a Windows
  client E2E in release acceptance.

**Tauri (v2)**
- The webview **silently no-ops** (no events, no invoke) without
  `capabilities/default.json` granting `core:default`.
- The assetProtocol scope **does not resolve `$VIDEO`** — use plain globs. With configurable
  media folders the scope is currently `**/*.mp4`; diagnose media errors via a `video.onerror`
  handler because error code 4 usually means the scope rejected the request, not a codec problem.
- H.264+Opus MP4 plays natively in WebView2 — no native decode path needed until AV1/HEVC.
- `tauri-build` requires `icons/icon.ico` (ours is ffmpeg-generated).

**Misc**
- League Live Client testing without a match: `--lol-url` + the httpmock pattern in
  `crates/clipline-lol/tests/markers_e2e.rs`; a tiny local mock server works against the
  real app (see plan 2026-06-11-clipline-event-markers.md).
- Storage GC is save-time only for now. Default cap is 10 GiB; `--disk-quota-gb <n>` overrides
  it and `0` disables it. GC deletes MP4s oldest-first with matching `.markers.json` sidecars,
  but intentionally refuses to delete the clip that was just saved even if that leaves the
  directory over budget.
- Settings saves restart the recorder service immediately. Bad window-capture titles pass
  validation if non-empty, then surface as service init errors. Hotkey support is intentionally
  limited to modifiers plus F-keys (`Alt+F10`, `Ctrl+Alt+F10`, `Ctrl+Shift+F9`, etc.). The Tauri
  global shortcut path remains registered, and a low-level Windows keyboard hook is installed as a
  fallback for focused games that do not deliver the registered shortcut.
- Trim/export is intentionally v1: finalized Clipline-authored MP4s only, H.264 video with optional
  Opus audio, one sample description per track, no frame-accurate boundary re-encode yet. Exports
  are keyframe-aligned: in snaps backward to the previous sync sample and out snaps forward to the
  next sync sample/EOF, so the exported range can be wider than the numeric in/out request.
- The main pane stacks `#review-empty` / `#review-viewer` / `#settings-page` on one grid cell.
  Any `display:` rule on those views **defeats the `[hidden]` attribute** — every stacked view
  needs an explicit `[hidden] { display: none }` restatement and an opaque background (the
  empty state once bled through the settings page).
- UI automation: occluded windows swallow synthesized clicks while `PrintWindow`
  (PW_RENDERFULLCONTENT) still captures the window content — reposition/topmost before
  clicking; `CopyFromScreen` shows black for accelerated webviews. If someone is at the
  machine, their live mouse/window-drags race synthesized input — coordinate with them
  instead of fighting for the cursor.
- Frontend logic is testable without Node: `ui/player-core.js` is pure (no DOM, no Tauri,
  exposed via `globalThis`) and `tests/player_core.rs` evaluates it in `boa_engine`
  (dev-dependency). Keep player math/formatting there, not in `main.js`, or it falls out of
  test coverage. `tests/ui_contract.rs` fails if anyone re-inlines styles/scripts into
  `index.html` or puts `controls` back on the video element.
- osu! play enrichment samples osu! window-title changes every 500 ms during game detection and
  stores them in the pending `.osu-enrichment.json` sidecar. When osu! omits `started_at`, the
  mapper prefers the latest matching title event before `ended_at`; failed plays without a match
  stay end-only, and passed plays still include 1 s of results-screen padding.
- osu! full-session saves now write title-only `ClipPlay` blocks immediately from window-title
  changes even without osu! API credentials; later API enrichment replaces those fallback plays
  with full score metadata. In Set plays, no `pp` plus rank other than `F` renders as
  `Incomplete`, and right-clicking an interval play exports that play via the same keyframe-aligned
  `export_clip` path as trims. Play exports request an `Artist - Title` filename and pass
  `includeMarkers: false`, so the resulting clip opens without the Set plays sidebar/timeline
  metadata.
- WebView2 layout: a CSS grid row only bounds its children if the track is sized — the
  `.app`/`.review-viewer` grids pin rows with `minmax(0, 1fr)` and shrink children carry
  `min-height: 0`. A content-sized row lets the video's intrinsic height push the control
  deck below the window (this exact bug shipped once and was fixed in review-player v2).
- `ddoc.md` Caveats section lists every externally-verified Windows API claim with nuance —
  check it before trusting API behavior.

## Checkpoint (2026-07-23): private bug reports and structured diagnostics

Clipline now initializes always-on structured JSONL diagnostics before settings and recorder
startup. First-party targets log at debug and dependencies at warn; a dedicated lossy 2,048-record
writer queue keeps capture work off disk I/O. Records are bounded to 16 KiB, rotate through five
4 MiB generations, expire after seven days, include session/process/thread/span identity, and
report dropped-event counts. A non-lossy writer command provides the bundle snapshot barrier.
Early panic capture writes a separately bounded forced backtrace, and release CI retains private
PDB symbols for 90 days.

Settings has a Support tab with a 10–4,000 character exact description, explicit disclosure,
prepare/file-and-size preview, separate send confirmation, cancel/retry/save/discard states, and
copyable private report ID. JavaScript errors and unhandled rejections enter the bounded native
diagnostic route. Support bundles contain only allowlisted structured/legacy/panic logs plus
manifest, system, safe-settings, and runtime JSON; logging-site hygiene and a second stable-alias
export redactor exclude paths, account/device identity, credentials, emails, and URL queries.
Recordings, screenshots, filenames, directory listings, raw settings, and Cloud/osu! secrets are
never bundled. The tray can open the actual diagnostics folder without the WebView.

The Support workflow now renders from one explicit `idle`/`preparing`/`prepared`/`uploading`/
`success` phase model. Its transient panels must keep explicit `[hidden] { display: none; }`
overrides because their grid display rules otherwise defeat WebView2's `hidden` presentation.
The description locks after preparation and upload failure/cancellation returns to the same
preview. Every build pins private submission to `https://support.dain.cafe/api/v1/reports`; build
configuration rejects attempts to substitute another destination. On Support, the settings footer
hides Save unless another tab is dirty. DOM-free phase tests plus CSS contracts guard the state
and visibility invariants.

The official intake lives in the separate sibling `clipline-support` repository. It streams
anonymous multipart uploads into bounded temporary files, validates ZIP central-directory and
manifest/hash constraints without filesystem extraction, uses SQLite/WAL plus private
S3-compatible encrypted objects, applies rotating HMAC source/global/storage quotas, retries
30-day cleanup in object-first order, backs up SQLite daily, and exposes only a server-rendered
GitHub OAuth/PKCE inbox for one immutable numeric administrator ID with server sessions, CSRF,
escaping, CSP, opaque downloads, notes/status, and immediate deletion. Clipline Cloud remains
untouched. The desktop uses the exact official HTTPS intake route in debug and release builds;
production health and readiness must remain green before shipping a client release.

## Checkpoint (2026-08-09): Purple theme

Settings > General now offers Purple (deep violet) alongside Booth and Classic. It uses the same
instant preview and save/discard transaction as the existing themes, persists as the `purple`
`UiTheme` value, and supplies the full alternate-theme CSS token set rather than maintaining a
parallel stylesheet. Booth remains the default. The UI contract compares alternate palette token
coverage, so future theme-token additions cannot silently leave Purple incomplete. A shared
`--logo-filter` also tints every in-app Clipline SVG to the active palette without duplicating the
asset; the installed Windows icon remains unchanged. Purple clip-kind labels deliberately split
into violet Replay, warm-gold Session, and teal Trim instead of using two adjacent violet shades.

## Checkpoint (2026-08-09): OLED theme

Settings > General now also offers OLED (true black). Its canvas is `#000000`, with only near-black
neutral panel elevation and restrained blue controls to minimize large illuminated areas. Clip
kinds stay blue Replay, warm-gold Session, and teal Trim; status/error colors and the in-app logo
remain theme-aware. The theme persists as the `oled` `UiTheme` value and overrides the same complete
token set as Classic and Purple.

## Checkpoint (2026-08-09): neutral Dark and Light themes

Settings > General now includes conventional neutral Dark and Light palettes. Dark uses charcoal
surfaces and familiar blue controls without the hue of Classic or the pure black of OLED. Light
uses soft-gray/white surfaces, dark text, blue controls, and `color-scheme: light` so native selects,
checkboxes, and scrollbars follow the palette too. Both persist through `UiTheme`, cover the full
alternate-theme token set, keep clip kinds distinct, and tint the in-app logo.

## Checkpoint (2026-08-09): PR #144 theme review hardening

Theme-sensitive controls no longer carry dark-surface-only color literals: destructive actions,
trim controls, hover fills, settings/game cards, Cloud errors, and common hairlines now reuse the
existing semantic palette tokens, keeping them legible in Light. The active capture glow follows
`--accent-rgb` and the stopped shade follows the theme scrim. One shared palette assertion now
checks token parity, clip-kind separation, and logo tinting for every alternate theme; all
`UiTheme` values share one persistence round-trip test. PR #144 is based directly on the current
`origin/develop`, which already contains PR #143.

## Checkpoint (2026-08-09): Pink theme

Settings > General now offers Pink (deep rose). It persists as the `pink` `UiTheme` value and uses
the existing instant preview, save/discard transaction, shared logo tint, and complete alternate
palette contract. Burgundy surfaces and rose controls keep recording red, success teal, and
warm-gold Session markers visually distinct without adding theme-specific component logic.

## Checkpoint (2026-08-17): Windows Nightly runner benchmark

Branch `benchmark-clipline-windows-nightly-runner` measured the exact signed Windows release
workload on one commit across caching/tooling variants; full evidence and run links are in
`docs/ci-windows-nightly-benchmark.md`. Production Nightly changed only in commit `420b85f`
(present on the branch) plus the follow-up extraction commit: install the official Tauri CLI 2.11.2
binary pinned by URL, exact
7,414,116-byte size, SHA-256, and reported version (measured 1–3s versus 10m04s source compile),
and make the Nightly rust-cache restore-only (`save-if: false`) because immutable sibling tags can
never restore one another's caches and the 1.568 GB save cost 2m35–3m18s. That pair reduces the
43m22s baseline to roughly 31 minutes. Every signing/updater/provenance/transactional/public-byte
verification is unchanged, and actions stay pinned to full SHAs.

Measured negatives that must not be re-tried blindly: dependencies-only and sccache did not beat
no-cache (complete warm sccache 26m56s at 88.7% hits, 1.468 GB across 1,582 cache objects; a
second warm dispatch reproduced the exact hit/miss counts but failed its post-build
`sccache --stop-server` bookkeeping); the two installers need two compilations because fixed
WebView2 runtime selection is compiled into the binary (executables differ); splitting tests from
Clippy duplicated 117s of compiler work for 146s of critical path. One paired NSIS zlib sample
saved ~4m50s of `makensis` time for +92 MB per download, and byte-identical packages are
impossible because the generated `uninstall.exe` embeds the compressor — LZMA stays unless the
size tradeoff is accepted. The full-target warm median (17m43s) is a same-ref-only GitHub result.

Namespace, Depot, and Blacksmith remain unmeasured because no account runner label is configured;
the workflow skips them correctly and the ranking is pending those variables. The production
verification now lives in `scripts/install-pinned-tauri-cli.ps1` (extracted from the benchmark
harness so the Nightly workflow no longer depends on benchmark machinery; the harness delegates to
it and still records the provenance JSON). The branch was merged to develop after review; do not
production-enable sccache/zlib/build reuse/parallel checks without the follow-up evidence the
report describes.

## What's next (rough value order; each gets its own plan)

1. **Auto-clip on importance** (ddoc §5): `importance ≥ threshold` → auto-save; marker kinds
   already carry importance.
2. **Next supported game investigation:** CS2 is the cleanest candidate because Valve Game State
   Integration is official and maps naturally to Clipline's event rail. Apex LiveAPI is promising
   after a local normal-match smoke test. TFT likely needs OCR/synthetic round markers plus Riot
   postgame data. Valorant/Fortnite should wait until there is a safe official data source worth
   integrating.
3. **Frame-accurate trim polish** (ddoc §11): re-encode only boundary GOPs, keep the current
   stream-copy path as the instant/lossless mode.
4. **In-app HEVC/AV1 playback** (ddoc §11): the encoder matrix (milestone 23) can record HEVC/AV1,
   but WebView2 can't decode them without OS extensions — Automatic avoids them and explicit picks
   warn. A native FFmpeg decode path feeding frames to the review player would close that gap.
   Smaller follow-ups from milestone 23: bundle the lgpl-shared ffmpeg into the installer and
   revisit NVENC/QSV arg tuning (only AMF + SVT-AV1 were verified live on this RDNA2 box).
5. **Multi-endpoint audio field validation:** exercise two or more physical/virtual playback
   endpoints, unplug/replug recovery, and saved per-clip selections through share/compilation on
   user hardware. A Sonar-style router/mixer remains a separate service scope.
6. **Polish toward release:** display-capture privacy warning (ddoc §9), borderless-fullscreen
   guidance (§8), WebView2-destroyed-when-minimized RAM trick (§4), installer/signing (§4).

Also worth knowing: the default `Videos\Clipline` folder on this machine holds test clips from the milestone
verifications (including `clip_1781160331.mp4` + sidecar — the marked test clip the library
demos nicely). The app may still be running in the tray from the last session.
