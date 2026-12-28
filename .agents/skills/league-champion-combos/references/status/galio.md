# Galio

Fixed. Found all 48 casts in one recording, 22 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 03-53\session_1798285981.mp4`, level 18.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.35s after the press, or up to 0.75s when it waits for W to end. It uses the `Buffered` rule. |
| W | Q, E, R and Flash dim while he charges and W stays bright. W turns blue when it goes off, by release or by itself after 2s. The cast counts from then. It uses the `AutoCharge2` rule. |
| E | Blue about 0.5s after the press. It uses the `UntargetedWindup` rule. |

- Q pressed right before Flash is shown before it. Combo used to show Flash first.
- `AutoCharge2` used to look for a gold border, but on his gold icon it showed on only one or two sides.
- Flash pressed during E did nothing.

## Not tested

- R, because it needs an ally.
- Flash right after W. The test script released those three presses at once, too fast for Clipline to see. It holds them for 50 ms now.
- Low ranks and a real match.
