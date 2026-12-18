# Recording and library performance

- [ ] Cover unchanged, changed and failed reads, stale analysis, explicit updates and overlapping refreshes with tests.
- [ ] Avoid repeated library work, reuse marker summaries and gallery results, and skip empty enrichment scans. Keep quota accounting independent of gallery visibility.
- [ ] Exercise snapshots across eviction, slow writers, errors and shutdown. Move replay muxing and quota checks to the ordered finalizer and bound outstanding work. Keep the save instant, ownership, and publication guarantees.
- [ ] Offload disk replay writes with bounded memory and preserve cleanup and error reporting.
- [ ] Reduce startup, polling and allocation work where safe. Preserve recovery of interrupted MP4s, overlay privacy, file identity checks and capture cadence.
- [ ] Measure local reads without modifying recordings, then run workspace tests and strict Clippy.
