# Stable and Nightly 1.1.0

Publish the same reviewed source to both channels at the requested 1.1.0 milestone.
The previous feeds serve Stable 1.0.2 and Nightly 1.0.20. The shared base is
`7752be6d`, including release-note generation and the rfd update. Each channel's
workflow builds the regular and standalone variants with its own update default.

- [ ] Confirm green CI on develop, fast-forward main and check both public feeds.
- [ ] Commit the plan before updating Cargo, Cargo.lock and Tauri to 1.1.0.
- [ ] Review the [Microsoft download](https://developer.microsoft.com/en-us/microsoft-edge/webview2/),
  [WebView2 runtime notes](https://learn.microsoft.com/en-us/microsoft-edge/webview2/release-notes/runtime/159)
  and [Edge Stable notes](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-relnote-stable-channel).
  The December 11 review retains x64 159.0.4402.55 and the January 10, 2027 deadline.
- [ ] Verify the CAB signature, size, hash and staged runtime version. Check both app
  package identities on the staged runtime, H.264/Opus playback and codec probes.
- [ ] Run workspace tests and warning-denied Clippy. Inspect the release-only diff
  and merge into develop after Ubuntu, Windows and review checks pass.
- [ ] Fast-forward main and confirm both remote branches match the release commit.
  Push immutable `nightly-v1.1.0` and `v1.1.0` there. Leave rolling promotion to CI.
- [ ] Review both unsigned artifacts and channel-specific notes. Obtain Dain's
  approval for each release-signing gate. Watch signing, both installation checks
  per channel and the workflow verification of all public downloads.
- [ ] Verify GitHub latest, the rolling Nightly, seven assets per release and all
  four update feeds. Record both results in handoff.md. Track Smart App Control On
  and in-place upgrade acceptance separately.
