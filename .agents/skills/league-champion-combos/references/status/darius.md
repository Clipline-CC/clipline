# Darius

Fixed. Found all 60 casts in one recording, 34 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 02-50\session_1798282220.mp4`, level 18.

Against enemy bots: `Videos\Clipline\2026-12-27 17-56\session_1798423013.mp4`, level 18. Found all 43 casts, no phantoms. One R was missed before `Targeted`.

| Cast | What the icon does |
|---|---|
| Q | Dims with E and R while he winds up, then blue about 0.9s after the press. It uses the `UntargetedWindup` rule. |
| W | Dims alone with a gold border about 0.1s after the press, then blue when the hit lands or it runs out, which isn't counted. It uses the `Channel` rule. |
| E | Blue about 0.35s after the press. |
| R | Blue 0.2–0.45s after the press, or later if he has to walk into range first. It uses the `Targeted` rule. |

- A kill resets R about 0.3s after its cooldown starts, with a white flash. Combo counts the cast once, and the next R too.
- R pressed during a stun or with no target did nothing.

## Not tested

A reset that runs out at a low rank. An R that missed up to 2s before could count then. Low ranks and a real match.
