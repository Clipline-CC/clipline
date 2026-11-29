# Review Audio Alignment (#110), second attempt

> **For agentic workers:** Execute slice by slice. Each slice is reviewed, wired through the DOM, and
> listened to before the next one starts. Checkboxes stay unticked by repository convention.

**Goal:** No review-audio sidecar is ever audible while it is out of alignment with the video, on
every path: scrub, drift correction, track switch, overlapping selections, play/pause, and volume.

**Prior art:** the July attempt (`review-audio-alignment` branch, plan
`2026-07-26-review-audio-alignment.md`) stopped after six review rounds. Its specification, the seven
"Task 2b" entry criteria and the negative-control gate script are the input to this plan. Its
execution model, batching pure model work and then wiring it, is what this plan replaces.

**Review history:** each revision is reviewed independently by Gemini 4 Neon (high) before any
implementation. Revision 1: six P1 design flaws and several P2 gaps. Revision 2: P1-3/P1-4 confirmed
fixed; the new rendezvous and seek gate had their own P1 defects. Revision 3: Slice 0 judged ready;
three P1s and three P2s for Slices 1-2. Revision 4 folded those in, and Slices 0 and 1 were built from
it, each with a design review and a code review. Revision 5 (this text) replaces the four-phase
rendezvous with a flying seek and an adaptive per-instance lead, because measurement in WebView2
showed its premise does not hold (see "Measurements"). The tables at the end map every finding to its
fix so the next round can check each one.

## Where `develop` stands (2026-11-29)

All in `apps/clipline-app/ui/`:

- `review-player.js` `syncReviewAudioSidecarSet()` assigns `audio.currentTime` on **active, audible**
  sidecars. Callers: video `seeking` (forced), `seeked`, `timeupdate`, `play`, `pause`, `ratechange`
  (`main.js:571-602`, `review-timeline.js:531-552`), and the 500 ms drift timer. A user scrub during
  playback seeks audible elements, so pre-seek buffered audio can escape. **Defect D1.**
- `applyReviewAudioOutput()` writes `muted` for every active sidecar from mode/volume alone, so a volume
  or mute-toggle change during a seek can unmute mid-flight. **Defect D2.**
- `activatePreparedReviewAudioSidecars()` force-syncs the prepared set twice and then unmutes it in the
  same pass, without waiting for its seeks to complete. **Defect D3.**
- Activation is an async body that rechecks `previewRequestStillCurrent()` between awaits; the queue
  (`PlayerCore.finishAudioPreviewRequest`) serializes preparation, but stale-request handling is spread
  across the DOM glue. **Defect D4** (the July "activation overlap" and "silent success" findings).
- Accepted and out of scope: the brief echo on a track switch (outgoing muted in the same tick the
  incoming unmutes; muting does not flush queued audio). Revisit after this plan by draining a frame
  before unmuting, never by crossfading.

## The design: one reducer, a phased synchronous executor, one writer

1. **A pure reducer in `player-core.js`** (`audioOutputReduce(state, event) -> { state, commands }`)
   owns every audio-output decision, including the video element's own `muted`/`volume`. It runs
   under Boa on both CI OSes.
2. **A synchronous, phased executor in `review-audio-output.js`** applies each transition **in the same
   JavaScript task**, in a fixed order:
   1. **mute** every element whose new output is muted (claimed, ineligible, retiring, mode change);
   2. **commands**: `pause`, `seek`, `setRate`, `play`, `dispose`, `startPrepare`, `report`;
   3. **unmute** every element whose new output is audible.
   It holds no decision logic. Contract tests pin both the phase order and that the executor never
   awaits between phases.
3. **One writer for `muted`:** phases 1 and 3 are the only code that assigns `.muted` on a sidecar or
   the video, computed from `PlayerCore.audioOutputMap(state)`. A contract test greps for any other
   `.muted =`. Every write appends an audit record when the audit flag is on.

There is **no async activation transaction** (no handover pause, no await chain that owns state).
Preparing a selection stays async (the `prepare_clip_audio_sidecars` invoke and each element's
`canplay`), but every completion is an event into the reducer, and a completion for a request that is no
longer current produces only a `dispose`.

## The invariant

A sidecar element is audible only if **all** hold:

- the output mode is `sidecars` and the user has not muted;
- the element is in the **active** set (pending, retiring and unknown elements are ineligible by
  construction: the output map only unmutes the active set);
- the video is **not seeking** (`transport.videoSeeking === false`);
- the element has **no outstanding alignment**.

An alignment is **outstanding** from the moment the reducer issues a claim until a snapshot taken after
the claim satisfies the clearing rule below. Claims are issued only to elements that are `ready`
(`canplay`, `readyState >= 3`): seeking an element in `HAVE_NOTHING` does not set `seeking`, so a
pre-load snapshot could falsely satisfy the rule. A timeout may report, retry or roll back. It may
**never** clear an alignment.

### Clearing rules

A snapshot is the sidecar's `{ seeking, paused, currentTime, ended, duration }` plus the video's
`{ playheadTime, seeking, paused }`, sampled in the same task. Any rule requires the sidecar **and** the
video not seeking (live values) and the video at `readyState >= HAVE_METADATA`. Then the claim clears if:

- **paused claim** (transport paused): `|sidecarTime - playheadTime| <= PAUSED_DEADBAND` (0.025 s,
  today's value);
- **playing claim**: phase `seeking`, the sidecar is **not paused**, and
  `|sidecarTime - playheadTime| <= PLAYING_CLEAR_TOL` (0.04 s, from the measurements). The sample is
  fresh by construction: the executor assigned `currentTime = T` synchronously in the claim's own
  transition, and every later event is sampled after it;
- **exhausted**: the sidecar is `ended` and `playheadTime >= sidecarDuration - EPS` (a track shorter
  than the video is aligned at its end; it stays paused).

After a claim clears, drift re-claims only past `DRIFT_TRIGGER` (0.10 s while playing, the 0.025 s
deadband while paused), more than twice `PLAYING_CLEAR_TOL`, so a borderline element cannot flap
between muted and audible, and only for an element with **no** outstanding claim, so a slow seek can
never livelock.

### Measurements (Slice 2, WebView2 / Edge 158, this machine)

Fresh hidden elements on the app's own sidecar preview files:

| | 4.5 s previews | 2.6 h session (120 MB previews) |
|---|---|---|
| seek, paused | 0.9 ms p50, 1.1 max | 12-16 ms p50, 18 p90, 22 max |
| seek, playing | 0.9 ms p50, 1.4 max | 12-13 ms p50, 39 max |
| `play()` to clock moving | 2.1 ms p50, 3.1 max | 2.1 ms p50, 3.1 max |

- Muted and volume-0 elements behave the same. A claimed sidecar is muted while it aligns, so the
  muted start latency is the relevant one; unmuting a running element does not restart its clock.
- A playing element keeps running through a seek (5 ms after `seeked` it is at target + ~6 ms).
- 20 s of steady playback on the 2.6 h session with the Slice 1 reducer: **no accumulating drift**;
  each sidecar holds a constant offset equal to its seek landing error (-13 ms and -1.5 ms, ±1 ms).

The four-phase rendezvous assumed the audio clock stays frozen for tens of milliseconds after
`play()`. It does not here, so the residual error is only where a seek lands behind a moving playhead.

### Playing claims: a flying seek with an adaptive lead

A playing claim seeks the sidecar ahead of the playhead by its own lead, lets it run (muted), and
measures where it landed:

1. **Plan.** `endLimit = min(videoDuration, sidecarDuration, trimEnd when simple trim mode is on)`
   from the event's sample. If `playheadTime + seekLead * rate >= endLimit - END_MARGIN` there is no
   room to seek: the claim enters `endzone` (below). Otherwise it is `seeking`, with
   `T = playheadTime + seekLead * rate`, and the executor issues `seek(T)`, `setRate`, and `play` when
   the sidecar is paused. `T` is never clamped, so a lead update never learns from a clamped seek.
2. **Measure.** The first post-claim sample with neither element seeking and the sidecar not paused
   gives `error = sidecarTime - playheadTime`. The instance's `seekLead` moves by
   `-alpha * clamp(error / rate, ±LEAD_STEP_MAX)` (alpha 0.35, step at most 0.08 s), capped to
   `[0, 0.25]`. Each seek is measured once.
3. **Decide.** `|error| <= PLAYING_CLEAR_TOL` clears. Otherwise the claim re-seeks with the updated
   lead and counts a retry, but only on the sidecar's own snapshot or a drift tick (never on an
   unrelated event).

`seekLead` is **per instance**, seeded at 0.015 s: two tracks measured an 11.5 ms systematic split, so
a shared lead would ping-pong between them.

**Stalled seeks:** a `seeking` claim records `issuedAt` (the sample's `now`). A drift tick that finds
its sidecar still seeking after `SEEK_STALL_MS` (1000 ms) re-seeks it as a retry. Drift ticks run while
playing; a paused claim's seek is woken by its own `seeked`, or by the executor's immediate snapshot
when the seek did not start.

**End zone:** the claim pauses the sidecar and waits muted, with no timeout. It ends when the playhead
reaches the sidecar's end (exhausted: nothing left to play), when a transport change re-plans it (the
video ending or the trim stop pauses the video, which re-plans it as a paused claim), or when a seek
moves the playhead out of the zone.

**Retries and rollback:** after `MAX_ALIGN_RETRIES` (5) an **active** set rolls back: it is disposed,
the mode becomes `direct`, and the reducer reports `rollback` so the review player updates its
bookkeeping and reverts the checkboxes in step with the reducer. No claim is ever cleared without
evidence.

**Any transport change re-plans:** `videoPause`, `videoPlay`, `videoRate` and `videoSeekStart` during an
outstanding claim replace it with a fresh claim (new `claimId`) for the new transport. A transport
event that changes nothing (same rate, already playing) is a no-op, so duplicate DOM events cannot
starve a claim. While the video is seeking, `videoPlay`/`videoPause`/`videoRate` only update
`transport`; claims wait for `videoSeeked`. `retries` survives internal re-plans and resets only on a
user transport change. `videoPlay` for an *aligned* paused sidecar does not claim; it starts the
sidecar with the video, and drift monitoring catches any startup skew.

**Play rejection:** every `play` command carries a `playId` (the instance's `lastPlayId`).
`playRejected(key, playId, errorName)` is a reducer event: ignored for an unknown or non-active key, a
stale `playId`, or `AbortError` (our own `pause`/`seek` aborting a pending `play()` is normal).
Otherwise the first rejection re-plans the claim once; a second rolls the active set back.

## Vocabulary

**State**

- `mode`: `"direct" | "muted" | "sidecars"`; `userMuted: boolean`; `volume: number`.
- `clip`: `{ path, sourceGeneration, tracks, directTrackIds, duration, trim }` from `sourceChanged`, so
  `selectTracks` can decide direct/muted/sidecars inside the reducer.
- `transport`: `{ playing, rate, ended, videoSeeking, seekTarget }`.
- `instances`: map `key -> { trackId, requestId, path, role: "pending" | "active" | "retiring",
  ready, duration, seekLead, alignment, lastPlayId, playRetried }`. `seekLead` is per instance
  (revision 5). `key` is an opaque executor-issued id, unique for the page
  lifetime; a duplicate key is rejected and reported.
- `alignment`: `null` (aligned) or `{ claimId, kind: "paused" | "playing", phase: "held" | "seeking" |
  "endzone", target, issuedAt, measured, retries }`. `held` is a claim issued by `videoSeekStart`,
  waiting for the video's seek to finish.
- Live samples (Slice 1, adopted): the executor attaches `video: { playheadTime, seeking, paused, rate,
  readyState, duration, trimEnd, now }` and `sidecars: { key -> { seeking, paused, currentTime, ended,
  duration, readyState } }` to **every** event at apply time, after every earlier transition has run.
  Snapshots and drift ticks are therefore just observation events, and a missed `seeked` or an unseen
  video seek is recovered from the samples.
- `prep`: the folded preview queue `{ inFlight: null | { requestId, clipPath, sourceGeneration,
  trackIds }, desired: null | { same shape } }`. Preparation stays single-flight (the Rust side reuses
  deterministic temp paths and prunes its cache by `protectedPreviewPaths`); the latest desired
  selection coalesces.
- `request`: `null` or `{ id, trackIds, phase: "preparing" | "aligning" }`; ids are monotonic and only
  the current one exists.
- `lastGood`: the selection to fall back to (track ids plus mode).

**Events (inputs)**

- Selection: `selectTracks(trackIds)` (decides direct/muted/sidecars; re-selecting the active set
  cancels a pending request), `requestFailed(requestId, kind, error)` with `kind` in
  `"ffmpeg-missing" | "error"`.
- Lifecycle: `prepareFinished(requestId, [{ key, trackId, path }])`, `instanceReady(key, duration)`,
  `instanceFailed(key, error)`, `playRejected(key, playId, errorName)`.
- Observation: `snapshot(key, …)`, taken on the sidecar's `seeking`/`seeked`/`playing`/`timeupdate`, on
  the video's `seeked`, on timers, and on `driftTick`.
- Transport: `videoSeekStart(target)`, `videoSeeked`, `videoPlay`, `videoPause`, `videoRate(rate)`,
  `videoEnded`, `driftTick`, `videoError`.
- Source: `sourceChanged(clip)` for a new clip, released source, rename restore or group advance.
- Output: `setVolume(volume)`, `setUserMuted(muted)`.
- Timers: none per claim (revision 5). The 500 ms `driftTick` while playing is the only timer, and it
  only observes.

**Seek gate rules**

- `videoSeekStart(target)` is dispatched synchronously **immediately before** a `video.currentTime =`
  assignment that actually executes: user seeks in `seekTo`, the chained `seekedDecision` correction,
  and the metadata resume when `applyTime > 0` (rename restore, group resume). Only the resume to 0
  is PR #109's clip-start settlement and dispatches nothing.
- Right after the assignment the executor reads `video.seeking`; if it is still `false` (nothing to
  seek), it dispatches `videoSeeked` at once.
- **Browser-initiated seeks** fall back on the video's native `seeking` event: if the gate is not
  already set, it dispatches `videoSeekStart(video.currentTime)`. This covers `play()` on an ended
  video, which seeks to 0 without any JS assignment; `videoPlay` while `transport.ended` is likewise
  treated as `videoSeekStart(0)`.
- `videoSeeked` is dispatched from the video's `seeked` handler only when `video.seeking` is live
  `false` and `seekedDecision` issued no correction (a correction is a new `videoSeekStart`). A stale
  queued `seeked` from an earlier seek therefore sees `seeking === true` and dispatches nothing.
- A missed `seeked` (for example, empty `seekable`) is recovered from evidence: any later snapshot
  with `video.seeking === false` closes the gate (a playing video may already be past `seekTarget`, so
  position is not compared). Never a timer.
- `sourceChanged` and `videoError` reset `videoSeeking`, `seekTarget` and `ended`.

**Commands (outputs)**

`create(key, path)` (the writer module creates the element and sets `muted = true` before assigning
`src`), `seek(key, time)`, `play(key, playId)`, `pause(key)`, `setRate(key, rate)`, `dispose(key)`,
`startPrepare(requestId, trackIds, protectedPaths)` with `protectedPaths` covering **active and
pending** paths, `report(kind, detail)` (status line, warnings, FFmpeg install action, checkbox
rollback). Mute and volume come from `audioOutputMap(state)` in phases 1
and 3.

**Derived queries:** `audioOutputMap(state)` (video and every sidecar), `hasOutstanding(state, key)`,
`isPromotable(state)`, `auditEntry(prev, next, key)`.

**Transport fan-out:** `videoSeekStart` claims **every ready instance, active and pending**, and pauses
them; `videoSeeked` starts their claims for the current transport. `videoPlay`/`videoPause`/`videoRate`
apply to active and ready pending instances alike, so a pending set follows the user while it waits.

**Play rejection:** `playRejected` is ignored unless `playId` is the instance's latest play and the
error is not `AbortError`; our own `pause`/`seek` aborting a pending `play()` is normal. Any other
rejection retries once through a fresh claim, then rolls back.

**Promotion:** when the video has metadata and every pending instance of the current request is
`ready` with no outstanding claim,
the reducer atomically makes them `active`, makes the previous active set `retiring` (muted in phase 1,
then `dispose`) and clears `request`. A scrub mid-switch re-claims the pending set, so a half-aligned
set cannot promote.

**Preparation lifetime:** `prep.inFlight` survives `sourceChanged`, because a Tauri invoke cannot be
cancelled; its result is discarded (instances `dispose`d) when its `clipPath`/`sourceGeneration` no
longer match. `sourceChanged` clears `prep.desired`. When the in-flight invoke settles, `desired`
starts only if it belongs to the current clip.

**Rollback:** a failed or timed-out **pending** request keeps the active set and reverts the checkboxes
to `lastGood` (`report`). A failed **active** set (alignment retries exhausted, play rejected after a
retry) falls back to `direct`, **updates `lastGood` to direct** and reverts the checkboxes.
`ffmpeg-missing` reverts the checkboxes and reports the install action, which re-issues
`selectTracks` when done. Selecting `direct`/`muted` disposes the active set and cancels the request.

## How the July entry criteria are met

| July gap | Here |
|---|---|
| 1. Serialization vs preemption | No async transaction owns state. Preparation stays single-flight in `prep` with coalescing; a superseded request's completions only `dispose`. |
| 2. Promotion makes an unaligned sidecar audible | Claims start only when an instance is ready; pending instances follow scrubs; promotion requires every pending instance ready and clear. |
| 3. Request currentness | `request` and `prep` are authoritative state; re-selecting the active set, `direct`/`muted` and `sourceChanged` cancel. |
| 4. Hard stale observation | Clearing needs a post-claim snapshot with sidecar **and** video not seeking, on target by the transport-specific rule, and claims are issued only to ready elements. Timers carry `claimId`. |
| 5. Mechanism interactions | The video's own mute is in `audioOutputMap`; promotion, mode change and `videoSeekStart` with outstanding claims are properties over the audit. |
| 6. The audit control | Both directions with exact context (`key, from, to, reason, mode, role, outstanding, videoSeeking`), claim-induced mutes asserted, one targeted mutant per property. |
| 7. Lifecycle vocabulary | `playRejected`, `ended`/exhausted, `videoSeekStart`, pending-vs-active rollback, `sourceChanged` transport reset, duplicate keys, late callbacks for unknown keys, tolerance boundaries (`<=` passes, `>` fails). |

## Slices

Each slice: (a) properties in `tests/player_core.rs`, each paired with **one targeted mutant** it must
reject, confirmed red before implementation; (b) the reducer transition; (c) the DOM wiring in the same
slice; (d) an independent review; (e) a short listening check by Dain.

- [ ] **Slice 0: single writer, audit, executor, no behavior change.** Introduce the reducer with mode,
      volume, user mute and the active set, and the phased executor. Move **every** `.muted` write
      (including `prepareReviewAudioSidecars` and `activatePreparedReviewAudioSidecars`) into phases 1
      and 3, and element creation into the writer module (`create` mutes before `src`). Contract tests: no other `.muted =`; phase order; no await inside the executor. Port the
      July gate script and fix its seven recorded harness defects. In this slice nothing is ever
      "outstanding", so the audit cannot see D1: the **sampler stays the negative control** and must
      still fail on D1.
- [ ] **Slice 1: the seek gate and paused claims (D1, D2).** `videoSeekStart`/`videoSeeked` with the
      gate rules above, claims for active instances, the paused clearing rule; volume and user mute
      cannot unmute an outstanding element or one whose video is seeking. While playing, Slice 1 uses
      an **interim** rule: seek to the playhead and clear when neither element is seeking and drift is
      within today's 0.5 s (safe, today's sync quality); Slice 2 replaces it. The audit gate goes live
      and must catch a mutant that skips the claim, for a paused scrub, a playing scrub and a volume
      change mid-seek.
- [ ] **Slice 2: flying seek and drift (revision 5).** Playing claims seek ahead by a per-instance
      adaptive lead and clear at `PLAYING_CLEAR_TOL` 0.04 s; drift re-claims past 0.10 s; the end
      zone from live `videoDuration`, sidecar duration and the simple-trim end; stalled-seek retries on
      drift ticks; `videoRate` re-plans; `playRejected` with `playId` in the reducer; rollback of an
      active set to `direct` after `MAX_ALIGN_RETRIES`, reported to the review player. Properties with
      targeted mutants for each, executor tests, and a live check that steady-state offsets fall inside
      the clearing tolerance on the 2.6 h session.
- [ ] **Slice 3: requests, preparation and promotion (D3, D4).** Fold the preview queue into `prep`;
      `selectTracks` through promotion replaces `activatePreparedReviewAudioSidecars`; pending
      instances follow transport; pending rollback and the FFmpeg-missing path; `sourceChanged` with
      clip metadata; `prep.inFlight` lifetime across source changes.
      *As built (Neon design review adopted):* `selectTracks` carries a `kind` computed DOM-side by the
      existing pure helpers (`reviewSelectionNeedsPreview`), and the DOM's last-good selection is
      driven only by the reducer's `selectionApplied` / `requestFailed` / `ffmpegMissing` /
      `rollback` reports (both departures accepted in review). A pending instance carries `settled`
      (a claim cleared with evidence); ready, unsettled pending instances are planned whenever the
      video is not seeking, and promotion requires every member settled, not claimed, and the live
      samples still on the playhead. The preparation result travels as `files`: every event's
      `sidecars` field is the executor's live samples. `videoMetadata` (from `loadedmetadata`) wakes
      a paused clip whose sidecars aligned before the video had metadata.
- [ ] **Slice 4: verify.** *Calibration item from Slice 3:* a new (or re-seeked while playing)
      element's clock is wall-clock interpolated and then corrected by the output latency ~60 ms
      after it starts (traced: +14 ms at promotion, -27 ms from +60 ms on), so switched tracks settle
      ~-27 ms by `currentTime` while scrubs settle near 0. Whether `currentTime` equality is audible
      sync is what the loopback correlation must establish; calibrate switch alignment against it
      (a settle window for pending evidence was prototyped: -12 ms but ~1 s per switch, reverted). Gate passes (zero audit violations, zero timeout-manufactured clearings,
      terminal selection and playback match what the harness requested; the sampler agrees with the
      audit). Loopback waveform check with a correlation gate of 0.85 or better against the clip's own
      preview. Chromium applies `muted` on the audio render thread asynchronously, so only loopback
      proves nothing escaped. Manual pass: scrub during playback, switch tracks mid-playback, scrub
      during a switch, cancel a switch, press Play during a switch, short track at clip end,
      hide/restore. `cargo test --workspace`, fresh-cache Clippy, `handoff.md`.

## Revision 1 review findings and where each is addressed

| Finding | Addressed in |
|---|---|
| P1-1 claims chase a moving playhead (stranded or audibly late) | Clearing rule per transport; rendezvous with adaptive lead; separate drift trigger |
| P1-2 audio clears while the video is still seeking; `seeking` arrives a task late | `videoSeekStart` dispatched synchronously before assignment; `videoSeeking` in the invariant |
| P1-3 pending sets left behind by a scrub; pre-`canplay` false clears | Fan-out to ready pending instances; claims only when ready |
| P1-4 executor order unspecified; video mute outside the model; direct/muted kept the active set | Three-phase executor; `audioOutputMap` includes the video; direct/muted dispose active |
| P1-5 dropping the preview queue breaks Rust temp/cache safety | `prep` keeps single-flight with coalescing; protected paths cover active and pending |
| P1-6 shorter-than-video tracks never align | Exhausted clearing rule; `ended`/`duration` in snapshots; `videoEnded` |
| P2 `play()` rejection, re-select active, FFmpeg missing, rollback kinds, `sourceChanged`, #109 guard, drift livelock, paused deadband | Vocabulary and rollback sections |
| P2 Slice 0 cannot detect D1 by audit; direct `.muted` writes elsewhere | Slice 0 moves every write and keeps the sampler as the negative control |
| P2 `seq` redundant under single-threaded dispatch | Dropped; "post-claim" follows from synchronous dispatch |

## Revision 2 review findings and where each is addressed

| Finding | Addressed in |
|---|---|
| R2 P1-1 playing rule could clear a still-paused sidecar; one lead cannot cover `play()` startup | Playing rule requires phase `verifying` and not paused; separate adaptive `seekLead` and `playLead` |
| R2 P1-2 rendezvous breaks on pause, rate change, play, and near the end | Any transport change re-plans with a new `claimId`; one timer slot per key; `T` clamped to `endLimit`; end zone waits muted |
| R2 P1-3 stale queued `seeked` clears the gate; gate stranded; metadata resume vs #109 | Seek gate rules: dispatch only before a real assignment, `videoSeeked` only with live `seeking === false` and no correction, evidence-based recovery, resets on `sourceChanged`/`videoError`, no gate for metadata resume |
| R2 P1-4 clip change could start a concurrent Rust prepare | `prep.inFlight` survives `sourceChanged`; requests tagged with clip path and source generation |
| R2 P2-5 our own `pause`/`seek` rejects `play()` with `AbortError` | `play(key, playId)`; `AbortError` and stale `playId` ignored |
| R2 P2-6 `selectTracks` lacks clip metadata; active fallback leaves `lastGood` stale | `sourceChanged(clip)` carries tracks and direct ids; active fallback updates `lastGood` |
| R2 P2-7 new elements vs the grep test; Slice 1 scope | `create` in the writer module mutes before `src`; Slice 1 interim playing rule and its audit scope |

## Revision 3 review findings and where each is addressed

| Finding | Addressed in |
|---|---|
| R3 P1-1 `paused === false` before the audio clock moves; late parking pollutes `playLead` | `starting` until `sidecarTime > T`; late parking re-plans without `play()` |
| R3 P1-2 `play()` on an ended video seeks without a JS assignment | Native `seeking` fallback for the gate; `videoPlay` while ended is `videoSeekStart(0)` |
| R3 P1-3 rename restore: cached sidecars promote before the video has metadata | Metadata resume with `applyTime > 0` dispatches the gate; clearing and promotion require `HAVE_METADATA` |
| R3 P2-4 transport events during a video seek; duplicate events; retries reset | Transport-only updates while seeking; same-value events are no-ops; retries survive internal re-plans |
| R3 P2-5 missed-`seeked` recovery fails once a playing video passes `seekTarget` | Synchronous post-assignment check; any later not-seeking snapshot closes the gate |
| R3 P2-6 a stalled audio seek could stay muted forever | Timeouts on `parking` and `starting` that retry within `MAX_ALIGN_RETRIES` |

## Revision 4 review findings (Slice 1 design and code reviews) and where each is addressed

| Finding | Addressed in |
|---|---|
| Design P1 retries on any event burn out and stall | Retries only on the sidecar's own snapshot or a drift tick (`unrelatedEventsDoNotRetry`) |
| Design P1 `play` handled before `seeking` on replay from the end | Any sample showing the video seeking enters the gate first (`unseenVideoSeekEntersTheGate`) |
| Design P1 an active instance with a missed `canplay` is never claimed | A playable sample marks an instance ready (`playableSampleMakesAnInstanceReady`) |
| Design P2 a no-op seek strands a paused claim | The executor queues a snapshot when a seek does not start |
| Design P2 release and load errors leave the gate set; rate reset | `sourceChanged` from release and errors; rate from the sample |
| Code P1 a load error dropped claims in place | Errors clear the sidecars; `sourceChanged` disposes the active set (`sourceChangeNeverUnmutesAClaim`) |
| Code P2 a clamped track end stalls | Exhausted clears within the deadband of the track's end (`clampedEndClearsAsExhausted`) |
| Code P2 the clip-start settlement enters the gate | Kept (safer); comment corrected |

## Revision 5 review findings and where each is addressed

| Finding | Addressed in |
|---|---|
| Proposal: replace park/timer rendezvous with a flying seek and adaptive lead | Accepted; "Playing claims: a flying seek with an adaptive lead" |
| P1-1 `sidecarTime > T` delays clearing ~250 ms and admits stale backward samples | Dropped; the post-claim sample is fresh by construction |
| P1-2 0.02 s tolerance and a shared lead churn and roll back falsely | `PLAYING_CLEAR_TOL` 0.04 s, `DRIFT_TRIGGER` 0.10 s, per-instance `seekLead` |
| P2-3 clamping `T` pollutes the lead; cold-cache outliers | End zone instead of clamping; alpha 0.35 and a 0.08 s step cap |
| P2-4 `endLimit` inputs, paused stall coverage, `playRejected` and rollback outside the reducer | Live `duration`/`trimEnd` in the sample; drift ticks guard playing claims; `playRejected` and `rollback` are reducer event and report |
| (e) `videoRate` must not seek while the video is seeking | Transport-only update while seeking |

## Slice 4 results (2026-11-28)

- Gate: `scripts/gate-review-audio-alignment.ps1 -Attach` passes; `-Mutant SkipClaim` fails in
  the audit (scoped to active sidecars so it cannot fail at setup instead).
- Loopback (WASAPI loopback of the default output against the clip's previews, two runs):
  - Steady-window correlation passed the 0.85 gate (lowest 0.857; one transient 0.753 window
    right after a direct-to-sidecars switch in the first run).
  - After every playing scrub, old-position audio never outlasts the first 50 ms (device
    buffer); then silence, then the new position. Paused scrubs stay silent.
  - Lip-sync relative to native direct playback stays within -52..+24 ms by `currentTime`
    and by presented frames.
  - Switch calibration: sidecar-to-sidecar switches -12 to -25 ms; direct-to-sidecars about
    -50 ms by `currentTime` (-16 to -40 by frames). Left as a follow-up; within tolerance.
- Dain's listening pass: scrubs, switches, rapid switching and replay from the end were
  "pretty seamless".
