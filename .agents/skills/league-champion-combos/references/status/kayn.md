# Kayn

Fixed. Found all 100 casts in two recordings. No phantoms. Before the fixes it found 22 of 38 in the first one and 26 of 62 in the second.

Recordings, both at level 18, before choosing a form:

- `Videos\Clipline\2026-12-26 06-11\session_1798294287.mp4`: 38 casts. R never cast, because Q moved him off the dummy first.
- `Videos\Clipline\2026-12-26 13-02\session_1798318964.mp4`: 62 casts, with R left to end, R ended early and full combos.

| Cast | What the icon does |
|---|---|
| Q | Blue about 0.1s after the press. |
| W | Dark with a red mark at once, like every other spell. Blue about 0.65s after the press. It uses the `UntargetedWindup` rule. |
| E | Changes color about 0.1s after the press while he's in shadow form. Blue when that ends, 1.7s later in the open. It uses the `Tint` rule. |
| R | Gray about 0.1s after the press, then new art about 0.9s after it while he's inside. A second press makes it dark again and ends R early. Blue about 0.7s later. It uses the `Possess` rule. |

- R also ends by itself after about 3s. That isn't counted as a cast.
- Flash pressed during W only goes off when W ends, about 0.6s later. Combo shows it there. During R it never goes off.
- E pressed again within 2.5s did nothing, and neither did Q while he was leaving R. Combo counted neither.
- The red mark that R puts on E changed E's color, so the next E was missed. That's fixed.

## Not tested

Both later forms, E through walls, low ranks and a real match.
