# Recover from live encoder timeouts

On Windows with Nightly 1.1.5, Big Walk, AMD H.264 MFT, 1080p60 VBR
and 30 s in-memory replays, playback of the game for 8–32 minutes
intermittently ended capture at 17:23 and 17:37 Eastern on December 15.
The encoder failed to request another frame within ten seconds. Capture
should resume without re-arming the buffer. The underlying trigger is unknown.

- [ ] Reproduce with injected input timeouts. Verify that stop, quota and
  ordinary backend errors retain existing behavior.
- [ ] Distinguish live input starvation from final drain failures. Preserve
  returned packets and log timing and frame progress without user content.
- [ ] Finalize the current recording, honor pending commands, then recreate
  the pipeline once. On recurrence skip that candidate using normal ranking.
  Bound attempts per recorder and leave settings alone.
- [ ] Verify split sessions, fallback, failure and existing capture paths with
  workspace tests and Clippy. Do not interrupt a live game for device tests.
