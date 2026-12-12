# Simplify the combo controls and speed up exports

- [ ] Test one playback checkbox, casts-only burn-in, disabled controls, and
  default-on recording with explicit opt-outs preserved.
- [ ] Measure a repeatable local export with a representative clip, timed HUD
  analysis, animated overlay preparation and FFmpeg encoding.
- [ ] Reuse verified analysis from playback, bound memory and invalidate on
  changes. Optimize measured rendering costs without changing the animation.
- [ ] Compare cold and warm timings and check frame timing, spam suppression,
  rollback, and audio preservation.
