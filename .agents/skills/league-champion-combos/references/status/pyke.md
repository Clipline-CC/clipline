# Pyke

Fixed. Found all 53 casts in one recording, 32 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 13-20\session_1798320001.mp4`, level 18.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.1s after the key is released, for a tap or a hold. |
| W | Dark about 0.15s after the press and for as long as he's hidden, 5s at most. Then it turns blue. It uses the `Channel` rule. |
| E | Blue about 0.4s after the press. |
| R | Nothing changes until it turns blue about 0.6s after the press. It uses the `UntargetedWindup` rule. |

- R pressed while Q is in flight waits for it, so it turns blue about 0.9s after the press.
- Q held past 3s gives up by itself. Combo doesn't count it.

## Not tested

Flash right after Q, because the test script pressed it too fast for Clipline to see. R again after a kill, low ranks and a real match.
