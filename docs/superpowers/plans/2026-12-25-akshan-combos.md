# Akshan combo detection

The Practice Tool recording has 57 casts. Clipline finds 23. Measurements are in `.agents/skills/league-champion-combos/references/status.md`.

- [ ] Reproduce the misses with synthetic HUD frames that copy the traced states and timings.
- [ ] Shared: accept an R cooldown behind a `1:10` timer, which leaves 44% of the icon blue, and a Flash timer with one bright pixel fewer. Raise the detector version.
- [ ] Q (`Boomerang`): count the single blue frame or white flash after a press. The steady cooldown starts when the boomerang returns.
- [ ] W (`Camouflage`): time the cast at the first blue or white frame, about 0.6s after the press, and confirm it with the gold border. Count the second press only when the cooldown follows it.
- [ ] E (`Swing`): count the hook when the swing icon appears. Count the swing and the jump only when a cooldown follows a press. A missed hook, an unused hook and a swing that ends by itself stay silent.
- [ ] Compare every press in the recording with the HUD, then rerun the Akali recordings because of the shared change.
