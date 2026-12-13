# Stable hotfix 1.1.2

Ship the first-run setup fix in #397 from main at 3739da8b. Keep League
combo support and the dependency changes on develop. Stable is 1.1.0 and
Nightly is 1.1.1. Keep the rolling Nightly release unchanged.

- [ ] Verify the Stable baseline, both feeds, tag availability and main CI.
  Review the complete diff from v1.1.0 and retain the wizard regression tests.
- [ ] Document the recurring Stable hotfix path in AGENTS.md and
  docs/release-updates.md, including how to bring main back into develop.
- [ ] Set Cargo, Cargo.lock and Tauri to 1.1.2. Review Microsoft's Fixed
  Version downloads and runtime notes. Verify WebView2 and test playback.
- [ ] Run workspace tests and warning-denied Clippy. Smoke-test fresh setup
  and replay. Review the metadata and documentation PR into main with
  Devin and wait for Windows and Ubuntu CI.
- [ ] Verify the remote main commit, the release diff and both feeds again.
  Push v1.1.2 at the verified commit and inspect the unsigned build, notes
  and runtime inputs before Dain approves release-signing.
- [ ] Verify the published Stable target, seven assets and public manifests.
  Record publication in handoff.md and merge main back into develop through
  a reviewed PR, retaining development changes and checking ancestry.
