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
three P1s and three P2s for Slices 1-2. Revision 4 (this text) folds those in; the tables at the end
map every finding to its fix so the next round can check each one.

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
2. **A synchronous, phased executor in `review-player.js`** applies each transition **in the same
   JavaScript task**, in a fixed order:
   1. **mute** every element whose new output is muted (claimed, ineligible, retiring, mode change);
   2. **commands**: `pause`, `seek`, `setRate`, `play`, `dispose`, `startPrepare`, `armTimer`;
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
- **playing claim**: phase is `verifying` (entered only after the sidecar's clock has visibly advanced
  past its parked target, see the rendezvous), the sidecar is **not paused**, and
  `|sidecarTime - playheadTime| <= PLAYING_CLEAR_TOL` (initially 0.06 s, tuned in Slice 2);
- **exhausted**: the sidecar is `ended` and `playheadTime >= sidecarDuration - EPS` (a track shorter
  than the video is aligned at its end; it stays paused).

After a claim clears, drift re-claims only past `DRIFT_TRIGGER` (initially 0.15 s), wider than
`PLAYING_CLEAR_TOL`, so a borderline element cannot flap between muted and audible, and only for an
element with **no** outstanding claim, so a slow seek can never livelock.

### Rendezvous (playing claims)

Seeking a sidecar *to* a moving playhead lands it behind by its seek latency, and starting it with
`play()` adds startup latency. A playing claim therefore runs four phases:

1. **parking**: `pause`, then `seek` to `T = min(playheadTime + seekLead * rate, endLimit - END_MARGIN)`,
   where `endLimit = min(videoDuration, sidecarDuration, trimEnd when a trim is active)`;
2. **parked**: the sidecar's seek completed (snapshot: not seeking, at `T`); a timer is armed for when
   the video playhead reaches `T - playLead * rate`;
3. **starting**: the timer fires with the live `claimId` and the executor calls `play(key, playId)`.
   `paused === false` alone proves nothing (the audio clock can stay frozen for tens of milliseconds
   while the output device starts), so the claim stays in `starting` until a snapshot shows
   `sidecarTime > T`, i.e. the clock is moving;
4. **verifying**: snapshots on the sidecar's `playing`/`timeupdate` and a short verify timer; the playing
   clearing rule decides.

If parking completes late (the playhead is already past `T - playLead * rate`), the claim updates
`seekLead` and re-plans immediately without calling `play()`, so seek overshoot never pollutes
`playLead`. `parking` and `starting` each arm a timeout that retries (counting toward
`MAX_ALIGN_RETRIES`); a stalled audio seek or start can therefore never stay muted forever.

`seekLead` adapts from measured seek durations (command to `seeked`), `playLead` from the shortfall
measured in `verifying` (behind: grow; ahead: shrink). Both are smoothed, shared across instances,
capped, and start at 0.15 s and 0.05 s. A missed verification re-plans with the updated leads; after
`MAX_ALIGN_RETRIES` the claim rolls back (below).

**End zone:** if `playheadTime + seekLead * rate >= endLimit - END_MARGIN`, there is no room to park.
The claim waits muted without a timeout; it ends by the exhausted rule, by `videoEnded`, or when a
seek moves the playhead out of the end zone.

**Any transport change re-plans:** `videoPause`, `videoPlay`, `videoRate` and `videoSeekStart` during an
outstanding claim replace it with a fresh claim (new `claimId`) for the new transport. A transport
event that changes nothing (same rate, already playing) is a no-op, so duplicate DOM events cannot
starve a claim. While the video is seeking, `videoPlay`/`videoPause`/`videoRate` only update
`transport`; claims wait for `videoSeeked` and never start a rendezvous against a frozen video.
`retries` survives internal re-plans and resets only on a user transport change. Re-planned claims: paused claims
seek straight to the playhead; playing claims start a new rendezvous. Old timers carry the old
`claimId` and become no-ops, and the executor keeps **one timer slot per key** (arming replaces).
`videoPlay` for an *aligned* paused sidecar does not claim; it starts the sidecar with the video, and
drift monitoring (`DRIFT_TRIGGER`) catches any startup skew.

## Vocabulary

**State**

- `mode`: `"direct" | "muted" | "sidecars"`; `userMuted: boolean`; `volume: number`.
- `clip`: `{ path, sourceGeneration, tracks, directTrackIds, duration, trim }` from `sourceChanged`, so
  `selectTracks` can decide direct/muted/sidecars inside the reducer.
- `transport`: `{ playing, rate, ended, videoSeeking, seekTarget }`.
- `leads`: `{ seekLead, playLead }` (adaptive, shared).
- `instances`: map `key -> { trackId, requestId, path, role: "pending" | "active" | "retiring",
  ready, duration, alignment, lastPlayId }`. `key` is an opaque executor-issued id, unique for the page
  lifetime; a duplicate key is rejected and reported.
- `alignment`: `null` (aligned) or `{ claimId, kind: "paused" | "playing", phase: "seeking" |
  "parking" | "parked" | "starting" | "verifying" | "endzone", target, retries }`.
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
- Timers: `alignmentTimer(key, claimId, kind)`.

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
pending** paths, `armTimer(key, claimId, kind, ms)`, `report(kind, detail)` (status line, warnings,
FFmpeg install action, checkbox rollback). Mute and volume come from `audioOutputMap(state)` in phases 1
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
- [ ] **Slice 2: rendezvous and drift.** The four-phase rendezvous, both adaptive leads, the end zone,
      re-planning on every transport change, one timer slot per key, retries and rollback to `direct`
      for an active set; drift claims only for unclaimed elements with hysteresis; `playRejected` with
      `playId`; exhausted tracks. Measure seek and play-start latency in WebView2 and tune
      `PLAYING_CLEAR_TOL`, the initial leads and `DRIFT_TRIGGER`.
- [ ] **Slice 3: requests, preparation and promotion (D3, D4).** Fold the preview queue into `prep`;
      `selectTracks` through promotion replaces `activatePreparedReviewAudioSidecars`; pending
      instances follow transport; pending rollback and the FFmpeg-missing path; `sourceChanged` with
      clip metadata; `prep.inFlight` lifetime across source changes.
- [ ] **Slice 4: verify.** Gate passes (zero audit violations, zero timeout-manufactured clearings,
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
