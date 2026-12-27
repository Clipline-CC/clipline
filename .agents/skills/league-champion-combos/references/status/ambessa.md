# Ambessa

Fixed. Found 82 of 83 casts in one recording, 69 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 00-42\session_1798274579.mp4`, level 18.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.1s after the press for 0.25s, then a 0.4s countdown, then the second Q's icon if it hit. |
| Second Q | Usable from about 0.9s to 4.4s after the first press. A press at 0.6s did nothing. Unused, the icon turns blue at about 4.4s, which isn't counted. |
| W, E | Blue about 0.1s after the press, with or without the dash. |
| R | Blue only 0.75–0.8s after the press, when its cast time ends. It now uses the `UntargetedWindup` rule, so it's shown at that moment. |

- Flash can't be used during R's cast. Both presses were ignored.
- The missed cast is a second Q whose cooldown stayed too faint for 0.15s.
- Two Qs were lost because the ability bar wasn't found over the pale base floor. That was shared code.

## Not tested

The second Q in a full combo. The script pressed it too early. Low ranks and a real match.
