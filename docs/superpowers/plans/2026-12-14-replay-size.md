# Live replay size estimate

- [ ] Exercise a 30-second 1080p replay, a long high-bitrate clip and incomplete custom input in the player-core tests.
- [ ] Scale Basic preset Mbps from the 60 FPS table in proportion to FPS, with a 1 Mbps floor. Keep legacy quality inference on the original table and preserve manual Advanced rates.
- [ ] Show the estimate in Recording and setup. Explain the FPS behavior in each mode. Check that the estimate, storage, saved settings and recorder use the same rate and apply FPS scaling only once.
- [ ] Identify video-only estimates and explain scene variation for VBR. Keep encoder quality targets and disk cache policy unchanged.
- [ ] Distinguish estimated replay RAM from the memory budget. Show disk storage explicitly, and check slider alignment on hover and drag at fractional display scales.
- [ ] Put Memory and Disk after Save length. Default unused cache folders to local app data, keep custom paths and native picker checks, and show incomplete disk settings in the Settings footer without arming Discard.
- [ ] Check live edits, presets, mode switching and setup in the UI, then run tests and Clippy.
