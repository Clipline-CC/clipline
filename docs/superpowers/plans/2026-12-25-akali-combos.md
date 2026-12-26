# Akali combo detection

- [ ] Reproduce the misses with synthetic HUD frames: the throw that shows one blue frame, a missed shuriken, an expiring mark, a stun, and a throw next to a block boundary.
- [ ] Time E1 when the throw icon goes away. Confirm it with the dash icon, its gold border or a steady cooldown. Count E2 only when the cooldown follows a press.
- [ ] Reuse Ahri's `DarkActivation` rule for W. Give Q a 0.85-second window for presses queued behind a dash or cooldown, without reordering Q-Flash.
- [ ] Allow E queued during the R dash and R1 pressed out of range. Accept a five-minute Flash timer that hides more of the blue cooldown.
- [ ] Compare every cast in both Practice Tool recordings with the HUD. The Flash change reaches every champion, so raise the detector version and keep old results until **Update combos**.
