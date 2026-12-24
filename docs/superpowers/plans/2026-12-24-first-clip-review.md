# First review of a new clip

Primary workload: a new two-track 1080p60 replay gets its gallery poster, then its separate audio files for the review mixer, with neither cached. Metric: median elapsed time per clip in a release build. Target: at most 30% of the baseline.

Baseline profile: about 650 ms per clip. Every FFmpeg launch hashes the 142 MB managed runtime first, which happens three times per clip. One of those launches only runs `-version` and another only copies audio packets.

- [ ] Hold the verified runtime files open without write or delete sharing between launches. Recheck the folder listing and file identities before each launch, release after a minute idle and release before a runtime swap. Fall back to full hashing when a file cannot be locked.
- [ ] Copy Opus tracks out of Clipline MP4s in process. Keep FFmpeg for files the MP4 reader does not support.
- [ ] Skip redundant stream probing for posters and wait on the child process instead of polling.
- [ ] Compare packets, decoded PCM and poster bytes with the previous output.
- [ ] Run the workspace tests and strict Clippy.
