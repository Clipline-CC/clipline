# Yuumi

Fixed. No phantoms.

Recordings, level 18:
- `Videos\Clipline\2026-12-26 20-27\session_1798345679.mp4`, alone: found all 42 casts, 31 before the first fix.
- `Videos\Clipline\2026-12-27 17-27\session_1798421261.mp4`, with an allied dummy: found all 48 casts, 25 before the second fix.

| Cast | What the icon does |
|---|---|
| Q | Goes dark about 0.1s after the press, and blue when the missile ends. That takes up to 2s while she's attached. It uses the `Channel` rule. |
| W onto an ally | Goes dark 0.35s to 0.45s after the press and comes back tinted blue with other art after 0.65s. It uses the `Attach` rule, and the cast is shown 0.1s after the press, when the jump begins. |
| W off an ally | Blue about 0.1s after the press. |
| E | Blue about 0.1s after the press. |
| R | No change on the icon until it turns blue 3.5s after the press, when the spell ends. It uses the `Finale` rule, and the cast is shown 0.1s after the press, when Q locks. |

- W does nothing without an ally nearby, or within about a second of attaching. Combo counted neither.
- E and R look the same while she's attached. Flash is locked then, and works again right after she leaves.

## Not tested

Very short or long jumps, W straight from one ally to another, an R that ends early because Yuumi is stunned (it won't be counted), low ranks and a real match.
