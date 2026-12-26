# Champion status

Champions are taken in the order of `apps/clipline-app/league-abilities.csv`. The next one is the first row not listed here.

Other rows in the CSV may already have rules from earlier work. They still need this check.

| Champion | State | Notes |
|---|---|---|
| Aatrox | Rules added before this skill | [Plan](../../../../docs/superpowers/plans/2026-12-24-aatrox-ahri-combos.md) |
| Ahri | Rules added before this skill | [Plan](../../../../docs/superpowers/plans/2026-12-24-aatrox-ahri-combos.md) |
| Akali | Fixed, in review | [#435](https://github.com/Clipline-CC/clipline/pull/435). Found all 74 and 19 casts in two recordings. Not checked at low levels. |
| Akshan | Fixed, needs a second game | Found all 57 casts in the recording the rules were tuned on, up from 23. See below. |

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

Still to test:

- E jump: press about 0.55s after the swing starts, from a more open spot. Every jump press so far came too late, except one at 868.93s that can't be told apart from the swing ending by itself. Clipline used to count that one. It no longer does, because the icon changed too soon after the press.
- Ending W early in the open: press about 2s after W. Presses at 1.3s were too early.
- W at rank 1–2, and Q pressed about 0.4s before its cooldown ends.
