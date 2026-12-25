# Aatrox Q stages, Ahri W and R, and E-Flash order

Written during review of #432, after the first implementation.

- [ ] Show separate art for Aatrox Q1, Q2 and Q3. Read the stage from the gold recast border and the `2` badge. Cover the ready flash, a border that is nearly drained, an unused recast and level-up arrows above the icon.
- [ ] Time Ahri W and each R dash when the icon goes dark and confirm it with the gold border. W's cooldown starts when all three flames hit or when they expire, so it can't mark the cast.
- [ ] Put an ability pressed before D or F ahead of that summoner spell when its cooldown appears later. Leave rules whose press doesn't start the cast alone.
- [ ] Compare against recorded HUDs. Casts and times that were already right must not move. Run workspace tests, Clippy and the ability editor tests.
