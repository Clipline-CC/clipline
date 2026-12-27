# Swain

Fixed. Found all 49 casts whose key presses were saved, 43 before. Six more casts have no saved press (see below). No phantoms.

Recording: `Videos\Clipline\2026-12-26 16-00\session_1798329657.mp4`, level 18.

| Cast | What the icon does |
|---|---|
| Q, W, E | Blue about 0.35s after the press, 0.2s if Flash follows. |
| E again, after a hit | The icon flashes white for two frames between two cooldowns. It uses the new `Pull` rule. Without the second press the icon stays lit for about 1.5s. |
| R | Blue about 0.6s after the press, for 2s. It uses the `UntargetedWindup` rule. |
| R again, Demonflare | Blue about 0.35s after the press. |

- R pressed again before its lock ended did nothing. Combo didn't count it.
- Clipline didn't save 6 of the 64 keys sent. The spells went off, so they're missing from the 49. That's a separate problem with saving key presses, which #564 fixes for new recordings.

## Not tested

E pulled late, low ranks and a real match.
