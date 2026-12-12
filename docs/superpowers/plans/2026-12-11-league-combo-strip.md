# League combo strip

- [ ] Add opt-in capture in League settings. Only sample fixed gameplay actions
  while a live match is recording and its exact game process owns the foreground.
  Suppress held keys, modifiers, chat and stale presses after focus changes.
- [ ] Keep timed actions separate from match events and bookmarks. Test the replay
  retention floor, full-session clipping, stale/absent data and nested trims.
- [ ] Resolve Q/W/E/R and summoner artwork from Data Dragon with offline labels.
  Omit attacks. Snapshot usable item IDs by slot at input time, including trinkets.
  Show a compact, animated bottom-left sequence
  synced to video time, including slow playback, pause and seek.
- [ ] Add a per-export burn-in option. Use verified FFmpeg with bounded temporary
  overlay inputs, preserve audio tracks and remove the extra overlay on baked clips.
  Test failure cleanup and ensure ordinary exports keep the fast path.
- [ ] Run workspace tests, warning-denied Clippy, playback and export checks. Update
  the handoff and leave the app ready for a Practice Tool check.
