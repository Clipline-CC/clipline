# Bard

Fixed. Found all 56 casts in one recording, 30 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 01-48\session_1798278501.mp4`, level 18.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.35s after the press. |
| W with charges left | Only the number in the corner changes, about 0.35s after the press. It uses the new `Charges` rule. |
| Last W charge | Blue about 0.4s after the press. |
| R | Blue about 0.6s after the press, when its cast time ends. It uses the `UntargetedWindup` rule. |

- `review()` flags the W casts as having no reaction, because it doesn't read the charge number.

## Not tested

E, which needs terrain and did nothing in the open. A charge coming back right after W was pressed, low ranks and a real match.
