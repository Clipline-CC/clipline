# Yasuo

Fixed. Found all 53 casts in one recording, 30 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 20-00\session_1798344010.mp4`, level 18.

Against enemy bots: `Videos\Clipline\2026-12-27 18-20\session_1798424442.mp4`, level 18. Found all 54 casts, no phantoms. Before the second fix, two were missing, seven were shown 0.3s to 0.7s off, and three phantoms were counted.

With R: `Videos\Clipline\2026-12-27 20-04\session_1798430685.mp4`, level 18. Found all 59 casts, no phantoms.

| Cast | What the icon does |
|---|---|
| Q, all three | Turns dark and partly blue about 0.1s after the press, because its short cooldown starts partly done. It uses the `Drop` rule. |
| W | Blue about 0.1s after the press. |
| E | Goes dark about 0.1s after the press for 0.4s, and flashes white after the dash. It uses the `Channel` rule. |
| R | Blue about 0.1s after the press. |

- Q pressed again while it was cooling down did nothing. Combo didn't count it.
- Q within 0.7s of the end of its cooldown darkens the icon less, and an early press used to match the white flash before it.
- R lights up only while an enemy champion is in the air, about 0.7s after the tornado was thrown. Pressed too early or too late, it did nothing.

## Not tested

Low ranks and a real match.
