# League Combo Strip

- [ ] Resolve League gameplay controls automatically (`PersistedSettings.json` / `input.ini`, global + per-champion + overrides), sampling only focused live matches at 4 ms with chat filtering and storing local `league_inputs` markers.
- [ ] Detect confirmed casts locally from the bottom HUD strip (auto-calibrated rail + blue cooldown wipes + champion profiles for Neeko, Lee Sin, Rakan, Kai'Sa, Twitch, Gnar and Viktor, with scoped Mega Gnar and Lee Sin recast art).
- [ ] Analyze saved clips in the background with versioned atomic checkpoints, priority preemption, gameplay/full-session pausing, 1–4 selectable decoders with paired-stream sharing, and title-bar progress.
- [ ] Render up to six animated icons in any corner during playback (media-time bounce/fade, Combo toggle, busy dimming) and support optional FFmpeg APNG burn-in preserving audio and editable trims.
