---
name: league-champion-combos
description: Check and fix Clipline's League Combo cast detection for one champion. Researches the abilities, sends a tester agent into a Practice Tool game, compares the recording with what Clipline detected, then writes and checks new detection rules. Use when the user says "do the next champion", "test <champion>", "run the combo tests", or asks to fix a champion's missed or phantom casts.
---

# League champion combos

Clipline detects a cast by watching the ability icons in the recorded HUD. The default rule expects an icon to turn cooldown blue within 0.5s of its key press. Many abilities don't do that, so each champion needs a check and sometimes its own rules.

One run covers one champion:

1. Pick the champion and read its abilities.
2. Write a test plan with worked-out timings.
3. Have a tester agent play one Practice Tool game.
4. Check every cast in the recording yourself.
5. Report. Fix the misses if the user asked for fixes, otherwise offer to.
6. Update `references/status.md`.

Paths below are relative to this skill's directory unless they start with `apps/`. Use `$env:TEMP\<champion>-test` as the work folder.

## 1. Pick and research

- The user names a champion, or "next" means the first row of `apps/clipline-app/league-abilities.csv` that isn't in `references/status.md`.
- A blank CSV cell means the `Standard` rule. It doesn't mean the ability was checked.
- Read the current rules: `apps/clipline-app/src/league_combo/hud.rs` and `hud/*.rs`.
- Read each ability on the LoL wiki: `https://wiki.leagueoflegends.com/en-us/<Champion>`, plus its ability detail pages. Write down for Q, W, E and R:
  - cast time, cooldown at max rank, cost
  - each recast: when it unlocks, when it expires, and whether the wait starts at the press or **after the cast time**
  - what ends it early: terrain, attacks, movement, crowd control, another ability, a takedown
  - when the cooldown starts: on cast, on hit, on return or when the effect ends
  - which abilities it locks, resets or replaces, and whether it needs an enemy champion or terrain
- Include the passive only if it changes an icon, a cooldown or what a key does.
- From that, list what could trip up detection: recasts, delayed cooldowns, icon swaps, charges, very short cooldowns, timers of a minute or more.

## 2. Plan the timings

Work out each press time from the numbers. Don't guess. Akshan lost two tests to this:

- W has a 0.5s cast and then a 1s wait, so a second press at 1.3s could never work. It needed about 1.6s or later.
- E's swing hit terrain 0.3–0.7s after it started, so jump presses at 0.7–1s came too late.

For anything with a recast or an early end, aim for the middle of its window and give the expected icon change.

Tests every champion needs, 3 repeats each:

- each ability alone, on a target if it needs one
- each recast: used, left to expire, and pressed just after it expires (looks for phantom casts)
- each ability that can miss: once hitting, once missing
- each ability pressed about 0.4s before its cooldown ends, computed from the cooldown shown in the calibration run
- each ability followed quickly by Flash, to check the order
- abilities used during another ability, if the kit allows it
- one full combo
- rank 1, **before** leveling to 18, for any ability whose cooldown or effect length changes a lot with rank

## 3. Run the game

Before starting:

- A Clipline build with the current rules is running, and League is open at its home screen with no game.
- Run `scripts/game-window.ps1`. It must list nothing always on top. Skydive's bar broke fullscreen once; ask the user to close it, since it ignores simulated input.
- Tell the user to keep off the mouse and keyboard.

Create the tester with `create_agent`:

- provider `omp/openai-codex/gpt-6.1-terra`, `settings: { modeId: "full", thinkingOptionId: "high" }`, unless the user picked another
- prompt: `references/tester-brief.md` with every `{{…}}` filled in

One invocation of this skill covers one Practice Tool game for that champion. Ask before starting another. End your turn and wait for the notification.

If the tester stops early, find out why before asking the user. Its fallback is to leave things as they are, so you may need to finish exiting the game through its menu.

## 4. Check the recording

The tester reports keys sent. **A sent key is not a cast**, and its opinions about causes are guesses. Judge every press from the video.

Recordings are in `~\Videos\Clipline\<date time>\session_*.mp4`. Wait until the title bar no longer says "Analyzing combos". Then, in one JS eval cell:

```js
const { open } = await import("file:///<this skill's folder>/scripts/hud.mjs");
globalThis.clip = open("<recording>.mp4", { log: "<work folder>/inputs.tsv" });
print(clip.table());                       // index, test, key, press time, detected cast times
print(clip.trace("W", 359.75, 3.5));       // icon states from that press on
clip.strip("<work folder>/w.png", [[359.5, 4], [395, 3]]);  // contact sheets, then read the image
```

- `table()` reads Clipline's saved analysis of this recording, and fails if there is none. Don't move or rename the clip first, because the analysis is stored by its path.
- Trace **every** press, not one per test. `blueNN` is the detector's cooldown score. Spells need 62 and two frames in a row.
- Icons react about 0.08–0.1s after a key press. A change sooner than that, or before the press, was not caused by it.
- Compare a press against a run without it. If the effect ended at its usual time, the press did nothing.
- Look at a strip of each state once. The trace can't tell a gold border or a swapped icon from a normal one.

Sort each press into: cast and detected, cast and missed, no cast and ignored, phantom, or can't tell. Count against casts that really happened.

Look for causes in the trace:

| Trace | Likely cause |
|---|---|
| Blue for one frame, then white and dark | The cooldown starts later. Two blue frames are required. |
| Blue more than 0.5s after the press | Cast time is longer than the `Standard` lookback. |
| No blue, icon or border changes | A recast or active state. See the `Recast`, `Duration` and `DarkActivation` families. |
| Steady blue with a score of 40–61 | Timer digits cover the blue. Probably affects other champions. |
| Blue with no press behind it | Expiry. Must not count as a cast. |

## 5. Report

Tell the user:

- casts that happened, detected and missed, per ability, with the cause of each miss
- phantoms and wrong order
- what the tests failed to cover, and whether that was the plan's fault
- which causes are shared code, so they may affect other champions

## 6. Fix

Follow `AGENTS.md`: a plan in `docs/superpowers/plans/`, a failing test, the change, the quality gates. Use a branch per champion from `develop`, or from the previous champion's branch if its rules are needed and it hasn't merged.

- Prefer an existing `Rule` in the CSV over a new one. Add a rule only when none fits the trace, and restrict it to the champion if it depends on that icon's colors.
- Fix shared causes in shared code, in their own commit. Bump `VERSION` in `apps/clipline-app/src/library/casts.rs` for those. A change to one champion's rules already changes its own cache key.
- Add new rules to the rule list in `scripts/league-ability-editor.cjs`, or to `presets` there if they only fit one champion.
- Write tests in `hud/tests/abilities.rs` with synthetic frames that copy the traced states and timings. Cover each miss, each expiry that must stay silent, and a cast next to a 12s block boundary.

Check the new rules against the recording. This is for omp's `bash` tool, where PATH is a Windows list separated by `;`. Git Bash uses `:` instead. Skip the first line if `cargo` is already found:

```bash
export PATH="$USERPROFILE\\.cargo\\bin;$PATH"
CLIPLINE_TEST_LEAGUE_VIDEO='C:/…/session_x.mp4' cargo test -p clipline-app --bin clipline-app print_local_combo -- --ignored --nocapture > casts.txt
```

Then `clip.table({ casts: await Bun.file("casts.txt").text() })`. Every real cast must show up, in order, with no phantoms. Run it on the recordings of earlier champions too if shared code changed.

Thresholds tuned on one recording can overfit. Suggest a second short game when a rule depends on a new color or timing, or when tests were left uncovered.

Commit locally. Open a pull request only when the user asks.

## 7. Record it

Update `references/status.md`: the result, open questions and recording path. Add a checkpoint to `handoff.md` with the fix.
