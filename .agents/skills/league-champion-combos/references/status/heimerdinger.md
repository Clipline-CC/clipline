# Heimerdinger

Fixed. Found 68 of 69 casts in one recording, 34 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 04-35\session_1798288552.mp4`, level 18.

| Cast | What the icon does |
|---|---|
| Q | Blue for a 1s lock with the number of turrets left. It starts up to 1.15s after the press, because he walks into range. It uses the `Windup` rule. |
| Q after R | The lock can finish while he waits. Then the icon is blue for one frame before a white flash. |
| W, E | Blue about 0.35s after the press. |
| R on or off | The icon dims for a moment about 0.1s after the press, and Q, W and E change their pictures. It uses the new `Toggle` rule. |

- R's full cooldown starts when the empowered spell is used, which isn't counted.
- Two Q presses during the lock did nothing.
- One R was missed. It never dimmed, and only W changed its picture because E was still flashing.

## Not tested

Q with no turrets left, low ranks and a real match.
