# Timestamped Logs and Current State for Plugins

**Goal:** Let a log plugin follow Unreal Engine games and know whether a match is running when Clipline starts late. Slice 3 of `2027-01-02-plugin-match-recording-design.md`.

**Problem:** `line_prefixes` match from the start of a line, but Unreal logs start each line with a time. And `backscan_bytes` ends at 64 KiB, while the last "match started" can be megabytes back.

## Steps

- [ ] Manifest: `line_format` (`plain` or `unreal`) and up to eight `state_prefixes`. Each state prefix has to start with a line prefix, so it never adds access to other lines. Both are part of the approved permissions, and approvals saved without them stay valid.
- [ ] Compare prefixes with what follows the Unreal time and frame. Pass on the whole line.
- [ ] Search the log backwards in 256 KiB chunks for the newest line per state prefix, up to 64 MiB. Send them once as `state_lines` before the first batch.
- [ ] Start the tail at the beginning of a line in that case, so a line that is still being written isn't lost.
- [ ] Skip the state if the log is older than the running game, because that run may have crashed in a match.
- [ ] SDK types, README and contract test.

## Edge cases to test

A state far back across chunk borders, a log without complete lines, a line that is still growing, an older log, and the same log read as `plain`.
