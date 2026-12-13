# First-time setup hotfix

Restore both setup paths without bypassing the shared settings write queue.
Keep unrelated settings and capture choices intact when replaying the wizard.

- [ ] Exercise the actual classic scripts with Boa and mocked Tauri commands.
      Reproduce the missing queue on fresh and replayed Finish. Cover rejection,
      retry, concurrent writes, duplicate actions and the recording boundary.
- [ ] Move the one settings queue into the shared app script. Build the wizard
      payload inside the queue and keep failed drafts out of the Settings form.
- [ ] Require Browse for folder changes, check shortcut conflicts before Review
      and accept existing valid quotas. Keep game rows and saved rules in sync.
- [ ] Serialize navigation, detection, cancellation and Finish. Preserve existing
      capture scope, audio sources and advanced options on replay. Show the
      effective choices on Review.
- [ ] Run focused wizard and UI tests, workspace tests and warning-denied Clippy.
