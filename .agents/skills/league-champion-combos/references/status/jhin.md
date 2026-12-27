# Jhin

Fixed. Found all 85 casts in one recording, 42 before. No phantoms.

Recording: `Videos\Clipline\2026-12-26 05-24\session_1798291480.mp4`, level 18.

| Cast | What the icon does |
|---|---|
| Q, E | Blue about 0.35s after the press. |
| W | Blue about 0.85s after the press. It uses the `UntargetedWindup` rule. |
| R | Blue about 0.1s after the press. It uses the new `Curtain` rule. |
| R shots | Half a second after the cast, the whole HUD turns transparent and loses its usual landmarks. Each shot turns the warm R icon blue about 0.1s after the press. |

- The rule remembers where the HUD was, and reads only R until the HUD looks normal again.

## Not tested

Stopping R early by moving, low ranks and a real match.
