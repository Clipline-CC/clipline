# Bel'Veth

Fixed. Found all 68 casts in one recording, 37 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 01-53\session_1798278821.mp4`, level 18.

Against enemy bots: `Videos\Clipline\2026-12-27 21-28\session_1798435716.mp4`, level 18. Found all 20 casts, no phantoms. Both Rs were missing before.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.1s after the press for 0.7s. Black corners then show which directions are on cooldown. A press toward one of them does nothing. |
| W | Blue about 0.6s after the press, when its cast time ends. It uses the `UntargetedWindup` rule. |
| E | Gray with a gold border and a 0.75s countdown, a white flash, then usable again. It uses the `Rearm` rule. |
| E to end it | Blue about 0.15s after the press. An unused E turns blue about 1.6s after the first press, which isn't counted. Flash ends it too. |
| R on a coral | Dark at once with the other spells while she eats it, then blue about 1.1s after the press, or later if she has to walk to it. It uses the `Devour` rule, and the cast is shown when she starts eating. |

- The cooldown refresh toggle doesn't reset Q's directions, so 21 of the Q presses did nothing.

## Not tested

Q with bonus attack speed, low ranks and a real match.
