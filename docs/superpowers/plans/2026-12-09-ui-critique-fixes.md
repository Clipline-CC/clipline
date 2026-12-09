# UI critique fixes (Impeccable critique 2026-12-09, 22/40)

Base: `develop` at `4809908b`. Branch: `feat/ui-critique-fixes`.

Source: Impeccable critique of the app UI (dual-agent design review + detector), 40 findings
(5 P1 / 15 P2 / 20 P3). The full findings table lives in the local critique snapshot
`.impeccable/critique/2026-12-09T07-47-01Z__apps-clipline-app-ui-index-html.md` (untracked).

Scope decisions (Dain, 2026-12-09): fix **everything**, core loop (record → share) first,
**themes left as-is** — F23 (kind→hue remap), F24 (Classic baseline red) and F34 (theme count)
are out of scope. Palettes/theme variable blocks stay untouched; element-level contrast fixes use
existing tokens. Nothing else is off-limits.

Slices run sequentially on this branch, one logical change per commit, TDD where there is logic
(`player-core.js` via `boa_engine`, `tests/ui_contract.rs` for DOM contract, Rust unit tests).

## Slice 1 — Shell, safety, status (Rust + UI)

- [ ] F2: user deletes go to the Windows Recycle Bin (unsafe confined to a `windows/` module behind
      a safe wrapper; neutral trait/tests first) with an in-app Undo toast; Cancel is the default
      focus; dialog names the clip title + thumbnail and warns on favorites; `aria-labelledby`.
      Quota GC auto-delete stays permanent (it must free space).
- [ ] F7: error toast — plain-language mapping for raw backend errors, dismiss button, auto-clear,
      `role="alert"` / `aria-live`, clear of pagination and the Create Clip bar.
- [ ] F8: global `:focus-visible` ring (2px accent, offset) on chips, cards, icon buttons.
- [ ] F1 + F9: rail states the replay-buffer state in words with a per-state dot; `aria-label`
      describes state, tooltip the action; RAM/child telemetry moves to a tooltip/Support.
- [ ] F6: quota readout tints at 85%/95% and explains auto-delete, linking Storage settings.
- [ ] F21: one clip-count rule everywhere; real number instead of "99+".
- [ ] F29: cloud default visibility Unlisted; remove the dead auto-upload-rules placeholder.
- [ ] F36: danger button hover ≥4.5:1.

## Slice 2 — Gallery

- [ ] F3: cards focusable (`tabIndex`, role, label, Enter/Space), arrow-key grid navigation,
      Delete key routes through the confirm dialog.
- [ ] F4 (gallery): header toolbar wraps/collapses at the 960×640 minimum; no clipped controls.
- [ ] F10: mute the dominant kind badge. F15: trash off the card hover / away from the star.
- [ ] F13: per-game card title formula; time always on line 2.
- [ ] F16: date buckets beyond "Earlier" (week/month). F18: "Group:" select → "Arrange by".
- [ ] F19: bulk Favorite / Add to group / Upload, Delete last and separated.
- [ ] F26: no-results names active filters + Clear filters; Cloud not-connected links Settings.
- [ ] F30: grouped context menu with separators, disambiguated labels.
- [ ] F32: kind chips single-select; Favorites / Has markers independent toggles.
- [ ] F35: search `::placeholder` ≥4.5:1. F39: replace bulk-bar side-tab border.
- [ ] F33 (gallery copy): game-neutral search placeholder.

## Slice 3 — Review editor

- [ ] F5: labeled "Copy to share"; export success offers Copy / Show in folder / Upload; Delete
      behind an overflow menu.
- [ ] F4 (review): compact transport layout below ~1050px stage width.
- [ ] F11: marker hover/focus tooltip; same-time markers stack with a count.
- [ ] F12: trim range defaults around the active marker (or playhead) — logic in `player-core.js`.
- [ ] F14: first Esc in Clip mode only leaves Clip mode; trim preserved.
- [ ] F20: visible shortcuts/help button. F22: "Clip" toggle → "Trim".
- [ ] F25: de-duplicate markers count / filename / audio / resolution badge.
- [ ] F37: Booth spree-row time contrast. F38: shortcuts dialog heading levels.
- [ ] F33 (review copy): notices sentence case, no "keyframe-aligned" jargon, duplicate shortcut row.

## Slice 4 — Settings, first-run, type floor

- [ ] F17: fixed-height settings shell with scrolling body. F28: merge to 5–6 tabs.
- [ ] F27: first-run quota description wraps. F40: drop discard-warning glow.
- [ ] F31: 11px label floor / 10px ruler across rail, cards, badges, first-run ticks.
- [ ] F33 (settings copy): "SET REGION" casing.

## Verify

- [ ] `cargo test --workspace` and fresh-cache `cargo clippy --workspace --all-targets -- -D warnings`.
- [ ] Re-screenshot gallery / review / settings at 1200×760 and 960×640 in Classic and Booth.
- [ ] Independent review (Neon) of the branch diff; re-run `/impeccable critique`.
- [ ] Update `handoff.md`.
