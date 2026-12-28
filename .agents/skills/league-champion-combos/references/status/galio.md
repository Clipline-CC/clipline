# Galio

Fixed. Found all 48 casts in one recording, 22 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 03-53\session_1798285981.mp4`, level 18.

With an allied dummy: `Videos\Clipline\2026-12-27 16-55\session_1798419320.mp4`, level 18. Found all 19 casts, no phantoms.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.35s after the press, or up to 0.75s when it waits for W to end. It uses the `Buffered` rule. |
| W | Q, E, R and Flash dim while he charges and W stays bright. W turns blue when it goes off, by release or by itself after 2s. The cast counts from then. It uses the `AutoCharge2` rule. |
| E | Blue about 0.5s after the press. It uses the `UntargetedWindup` rule. |
| R on an ally | Blue about 0.1s after the press. |

- Q pressed right before Flash is shown before it. Combo used to show Flash first.
- `AutoCharge2` used to look for a gold border, but on his gold icon it showed on only one or two sides.
- Flash pressed during E did nothing.
- Flash right after W works, and Combo lists W first. Flash during R did nothing.

## Not tested

- Low ranks and a real match.
