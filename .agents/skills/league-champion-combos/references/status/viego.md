# Viego

Fixed. Found all 47 casts in one recording, 21 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 19-00\session_1798340410.mp4`, level 18.

Against enemy bots: `Videos\Clipline\2026-12-27 21-45\session_1798436705.mp4`, level 18. Found all 29 casts, no phantoms, including Q, W and E of Swain, whose body he took over twice, and R to leave it.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.3s after the press. |
| W | A gold border 0.1–0.3s after the press while he charges, then blue when the dash goes off. The cast counts from the border. It uses the `Storm` rule. |
| E | Goes dark 0.1–0.2s after the press while the mist lasts. It uses the `Channel` rule. |
| R | Blue about 0.6s after the press. It uses the `UntargetedWindup` rule. |

- E pressed while the mist was still up or cooling down did nothing. Combo didn't count it.
- W can't use a rule that waits for the key to be released, because a borrowed champion's W can be instant. With `Storm` those still count from their cooldown.

## Not tested

Bodies other than Swain's, low ranks and a real match.
