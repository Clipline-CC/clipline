# League combo bindings and independent timing

- [ ] Resolve only gameplay bindings from the detected game installation.
  Cover alternate and modified casts, mouse buttons, champion overrides, explicit
  unbinds, partial saves, changes on disk and missing configuration.
- [ ] Add per-action overrides under League settings. Keep the existing opt-in,
  validate replacements and keep League files read-only.
- [ ] Move sampling to a recording-scoped worker with a live-match timeout,
  exact foreground process checks, bounded delivery and prompt shutdown.
  Test held keys across focus, modifier and profile changes and rapid taps.
- [ ] Keep old sidecars readable and preserve the resolved keycap through
  review, nested trims and optional burn-in. Never capture chat text or attacks.
- [ ] Verify the isolated build while the previous test build remains available.
