# Champion status

Champions are taken in the order of `apps/clipline-app/league-abilities.csv`. The next one is the first row not listed here.

Other rows in the CSV may already have rules from earlier work. They still need this check.

| Champion | State | Notes |
|---|---|---|
| Aatrox | Rules added before this skill | [Plan](../../../../docs/superpowers/plans/2026-12-24-aatrox-ahri-combos.md) |
| Ahri | Rules added before this skill | [Plan](../../../../docs/superpowers/plans/2026-12-24-aatrox-ahri-combos.md) |
| Akali | Fixed | [#435](https://github.com/Clipline-CC/clipline/pull/435). Found all 74 and 19 casts in two recordings. Not checked at low levels. |
| Akshan | Fixed | Found all 57 and 148 casts in two recordings. On the second, before its own fixes, 143 of 148. See below. |
| Alistar | Partly screened, no custom rules | Found 41 of 42 casts, and all 42 after a shared fix. W, Q, E, R and Flash alone work. See below. |

## Alistar

Recording: `Videos\Clipline\2026-12-26 00-04\session_1798272272.mp4`, level 18.

- The missed Q had a half-drawn first cooldown frame, then a steady score of 60. The detector wanted 62 and forgot the press after a partial frame. Both are shared code.
- He ran out of mana 2:41 into the recording, so most later presses did nothing.

Still to test: W into Q at 0.12s and 0.25s, Q into W, the full combo, and more W casts.

## Akshan

Recording: `Videos\Clipline\2026-12-25 21-05\session_1798261529.mp4`, level 18. Times are from the key press.

| Cast | Found before the fix | What the icon does |
|---|---|---|
| Q | 3 of 11 | Blue for 1–2 frames at about 0.35s, white, then dark. The steady cooldown starts at about 1.2s, or sooner if the boomerang is back. |
| W | 0 of 12 | Blue for 0–3 frames at about 0.6s, white, gold border with a 1s countdown, then ready to end at about 1.6s. Runs out by itself at 2.7–3.0s in the open. |
| W to end it | 3 of 3 | Blue about 0.1s after the press. |
| E hook | 2 of 12 | Swing icon with a gold border at about 0.08s, no blue. Q, W and D dim. With no terrain it turns blue at about 0.35s. Unused, it expires at 2.1s. |
| E swing | 6 of 6 | Blue about 0.1s after the press with a 0.5s countdown, then the full cooldown when the swing ends. |
| R | 8 of 8 | Blue about 0.1s after the press with a 0.5s countdown and a gold border. Fires by itself at 2.6s. |
| R to fire early | 0 of 3 | Blue about 0.1s after the press, but the `1:10` timer holds the score at 44–55. Shared code. |
| Flash | 1 of 2 | Blurry `5:00` digits: 6 bright pixels where 7 are needed. Shared code. |

### Second game

Recording: `Videos\Clipline\2026-12-25 22-56\session_1798268163.mp4`. It covers W at rank 1 and everything else at level 18.

- The rules from the first game found 143 of 148 casts with no phantoms. Missed: 2 hooks, 1 Q and 2 early R shots.
- After small fixes they find all 148, and the other recordings are unchanged. These fixes have not been tried on a new recording.
- All 25 jump presses made during a swing were real casts. Without a jump the swing ran for about 1.8s after the swing press. The jump always cut it short.
- Q pressed 0.3–0.6s before its cooldown ends does nothing. The game doesn't queue it.
- Q sometimes goes dark with no blue or white frame.

Still to test: Q then Flash, and E then Flash, more than once. A real match, other HUD scales, and Q, E and R below max rank.
