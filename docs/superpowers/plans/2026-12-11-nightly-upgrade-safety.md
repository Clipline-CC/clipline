# Nightly upgrade and file safety

Cover the four release risks reproduced against 93f48b0b. Use isolated fixtures for disk mutations.

- [ ] Reproduce a rejected network media folder with cleanup enabled. Warn on startup and disable automatic deletion when falling back. Preserve valid roots and unrelated preferences.
- [ ] Reproduce a locked member sidecar during ungroup. Preflight compilations, commit membership, then invalidate generated files using the existing cleanup policy.
- [ ] Reproduce a new or edited CS2 config after preview. Carry the reviewed state through confirmation and refuse stale replacements. Retain rollback and cancellation semantics.
- [ ] Exercise a background transition during a failed track-selection save. Keep the failure visible to export until a successful save and suppress stale UI notifications.
- [ ] Run focused tests, workspace tests and Clippy. Land the fixes on develop before preparing Nightly separately.
