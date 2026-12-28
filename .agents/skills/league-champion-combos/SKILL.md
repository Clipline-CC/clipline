---
name: league-champion-combos
description: Check and fix Clipline's League Combo cast detection for one champion. Researches the abilities, sends a tester agent into a Practice Tool game, compares the recording with what Clipline detected, then writes and checks new detection rules. Use when the user says "do the next champion", "test <champion>", "run the combo tests", or asks to fix a champion's missed or phantom casts.
---

# League champion combos

Clipline detects a cast by watching the ability icons in the recorded HUD. The default rule expects an icon to turn cooldown blue within 0.5s of its key press. Many abilities don't do that, so each champion needs a check and sometimes its own rules.

Most champions work with the default rule, so screen first and only dig where it fails:

1. Pick the champion and read its abilities.
2. Write a scripted test plan with worked-out timings.
3. Have a tester agent run it in one short Practice Tool game.
4. Let `review()` find the suspicious presses, and check those in the recording yourself.
5. Nothing wrong: record it and move on. Otherwise fix the rules and check them against the recording.
6. Write `references/status/<champion>.md`, and open a pull request for that champion.

The user wants this to run by itself. "Next champion" covers everything above for that champion, including fixes. "Next five" means repeat it five times without asking in between. Stop and ask only when a game can't be played, a champion isn't available, or a third game for the same champion seems necessary.

Paths below are relative to this skill's directory unless they start with `apps/`. Use `$env:TEMP\<champion>-test` as the work folder, and a new one for every game, such as `<champion>-test2`. One log must cover one recording.

## 1. Pick and research

- The user names a champion, or "next" means the first row of `apps/clipline-app/league-abilities.csv` that has no file in `references/status/`. Name the files in lowercase letters and digits only, such as `belveth.md`.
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

Write the plan as a batch for `scripts/input.ps1`. It plays the whole list without an agent step in between, which took most of the time in earlier games. `[reset]` runs before every test, `[A x5]` repeats a test, and `noreset` skips the reset:

```
[reset]
0 | move | HOME
60 | rclick
100 | move | REFRESH
80 | lclick
1200 | lclick
150 | move | GROUND
800 | wait
[Q x3]
0 | key | Q | 50
[Qready x2]
0 | key | Q | 50
9800 | key | Q | 50
```

The tester fills in `HOME`, `REFRESH`, `DUMMY` and `GROUND`. Use only those names for positions. Each run takes about 4s plus its own keys, so 50 runs fit in five minutes.

Abilities can kill, push or outrun a dummy, so start each test that needs one with a fresh dummy at the same place on screen:

```
0 | move | 42 | 999
80 | lclick
180 | move | 42 | 116
80 | lclick
120 | move | DUMMY
80 | lclick
200 | move | 42 | 51
80 | lclick
120 | move | DUMMY
500 | wait
```

That scrolls the panel down, spawns an enemy dummy and scrolls back up.

For spells that need an ally, an **allied** dummy works. Move the cursor to the spot, send Shift+N (`kd SHIFT`, `key 4E 60`, `ku SHIFT`) and left-click to place it. It stays there for the whole game. Shift+M (`4D`) removes all dummies. If a spell moves the ally, put both steps at the end of `[reset]`.

An ability that is still active often can't be cast again, even with its cooldown reset. Alistar's E blocked itself for 5s. Give those tests a trailing `wait` as long as the effect, or put other abilities between them.

Work out each press time from the numbers. Don't guess. Akshan lost two tests to this:

- W has a 0.5s cast and then a 1s wait, so a second press at 1.3s could never work. It needed about 1.6s or later.
- E's swing hit terrain 0.3–0.7s after it started, so jump presses at 0.7–1s came too late.

For anything with a recast or an early end, aim for the middle of its window and give the expected icon change.

Tests every champion needs, 3 repeats each:

- each ability alone, on a target if it needs one
- each recast: used, left to expire, and pressed just after it expires (looks for phantom casts)
- each ability that can miss: once hitting, once missing
- one basic ability pressed about 0.4s before its cooldown ends
- each ability followed quickly by Flash, to check the order
- abilities used during another ability, if the kit allows it
- one full combo

If the kit needs positioning, such as terrain, allies or a moving target, put those tests in a second game with `references/tester-brief.md`, which calibrates each ability first. Test rank 1 there too, for abilities that change a lot with rank.

## 3. Run the game

Before starting:

- A Clipline build with the current rules is running, and League is open at its home screen with no game.
- Run `scripts/game-window.ps1`. It must list nothing always on top. Skydive's bar broke fullscreen once; ask the user to close it, since it ignores simulated input.
- Tell the user to keep off the mouse and keyboard.

Create the tester with `create_agent`:

- provider `omp/openai-codex/gpt-6.1-terra`, `settings: { modeId: "full", thinkingOptionId: "high" }`, unless the user picked another
- prompt: `references/screening-brief.md` with every `{{…}}` filled in, and the plan saved as `plan.txt` in the work folder

End your turn and wait for the notification.

If the tester stops early, find out why before asking the user. Its fallback is to leave things as they are, so you may need to finish exiting the game through its menu.

## 4. Check the recording

The tester reports keys sent. **A sent key is not a cast**, and its opinions about causes are guesses. Judge every press from the video.

Recordings are in `~\Videos\Clipline\<date time>\session_*.mp4`. Wait until the title bar no longer says "Analyzing combos". Then, in one JS eval cell:

```js
const { open } = await import("file:///<this skill's folder>/scripts/hud.mjs");
globalThis.clip = open("<recording>.mp4", { log: "<work folder>/inputs.tsv" });
print(clip.review());                      // presses that don't look right, with the reason
print(clip.table());                       // index, test, key, press time, detected cast times
print(clip.trace("W", 359.75, 3.5));       // icon states from that press on
clip.strip("<work folder>/w.png", [[359.5, 4], [395, 3]]);  // contact sheets, then read the image
```

- `table()` reads Clipline's saved analysis of this recording, and fails if there is none. Don't move or rename the clip first, because the analysis is stored by its path.
- `review()` compares each press with how its icon reacted. On the first Akshan game it flagged all 34 misses and 3 presses that were fine. It can't tell a recast from an effect that ended by itself, so also trace one run of each test, and every recast.
- Trace every flagged press. `blueNN` is the detector's cooldown score. Spells need two frames in a row at 55 or more, one of them at 58.
- Icons react 0.06–0.12s after a key press. A change sooner than that, or before the press, was not caused by it.
- Compare a press against a run without it. If the effect ended at its usual time, the press did nothing.
- Look at a strip of each state once. The trace can't tell a gold border or a swapped icon from a normal one.

Sort each press into: cast and detected, cast and missed, no cast and ignored, phantom, or can't tell. Count against casts that really happened.

Look for causes in the trace:

| Trace | Likely cause |
|---|---|
| Blue for one frame, then white and dark | The cooldown starts later. Two blue frames are required. |
| Blue more than 0.5s after the press | Cast time is longer than the `Standard` lookback. |
| No blue, icon or border changes | A recast or active state. See the `Recast`, `Duration` and `DarkActivation` families. |
| Steady blue with a score of 30–57 | Timer digits cover the blue. Probably affects other champions. |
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
- A spell that needs a target and otherwise fits the default rule gets `Targeted`. When the target is out of range, the champion walks first, and the cooldown can start up to 2s after the press. Leave it out for champions who change form, because their icons can turn blue without a cast.
- For a spell on `Windup`, `UntargetedWindup` or `Buffered`, also add its usual time from the press to the cooldown in `apps/clipline-app/league-cast-times.csv`. Take the median of casts with a single press, without Flash and without walking into range. Leave it blank if the time varies, for example with the length of a dash or a charge, or if a `Buffered` spell needs an enemy nearby.
- Add new rules to the rule list in `scripts/league-ability-editor.cjs`, or to `presets` there if they only fit one champion.
- Write tests in `hud/tests/abilities.rs` with synthetic frames that copy the traced states and timings. Cover each miss, each expiry that must stay silent, and a cast next to a 12s block boundary.

Check the new rules against the recording. This is for omp's `bash` tool, where PATH is a Windows list separated by `;`. Git Bash uses `:` instead. Skip the first line if `cargo` is already found:

```bash
export PATH="$USERPROFILE\\.cargo\\bin;$PATH"
CLIPLINE_TEST_LEAGUE_VIDEO='C:/…/session_x.mp4' cargo test -p clipline-app --bin clipline-app print_local_combo -- --ignored --nocapture > casts.txt
```

Then `clip.table({ casts: await Bun.file("casts.txt").text() })`. Every real cast must show up, in order, with no phantoms. Run it on the recordings of earlier champions too if shared code changed.

Thresholds tuned on one recording can overfit. Suggest a second short game when a rule depends on a new color or timing, or when tests were left uncovered.

Give each champion one branch and one pull request into `develop`, even if only the status file changes. Never merge it. If the skill or shared detector changes it needs aren't in `develop` yet, base the pull request on their branch so it shows only this champion. Answer review comments that are right, and leave the rest with a reason.

## 7. Record it

Write `references/status/<champion>.md`: the result, how many casts were found, what each unusual icon does, what is still untested, and the recording path. Say plainly if a champion couldn't be tested. Add a checkpoint to `handoff.md` only when detector code changed.
