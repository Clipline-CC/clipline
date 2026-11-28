# Review Audio Alignment (#110), second attempt

> **For agentic workers:** Execute slice by slice. Each slice is reviewed, wired through the DOM, and
> listened to before the next one starts. Checkboxes stay unticked by repository convention.

**Goal:** No review-audio sidecar is ever audible while it is out of alignment with the video, on
every path: scrub, drift correction, track switch, overlapping selections, play/pause, and volume.

**Prior art:** the July attempt (`review-audio-alignment` branch, plan
`2026-07-26-review-audio-alignment.md`) stopped after six review rounds. Its specification, the seven
"Task 2b" entry criteria and the negative-control gate script are the input to this plan. Its
execution model, batching pure model work and then wiring it, is what this plan replaces.

**Review history:** revision 1 of this plan was reviewed independently (Gemini 4 Neon, high) before any
implementation. It found six P1 design flaws and several P2 gaps; revision 2 (this text) addresses all
of them. They are listed at the end so a later round can check each one.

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

### Clearing rule and convergence while playing

A snapshot is `{ seeking, currentTime, ended, duration, paused }` of the sidecar plus the video's
`{ playheadTime, seeking }`, sampled in the same task. It clears the live claim only if the sidecar is
not seeking, the video is not seeking, and either:

- **paused transport:** `|sidecarTime - playheadTime| <= PAUSED_DEADBAND` (0.025 s, today's value); or
- **playing transport:** `|sidecarTime - playheadTime| <= PLAYING_CLEAR_TOL` (initially 0.06 s; tuned
  in Slice 2 by measurement); or
- **exhausted:** `ended` and `playheadTime >= duration - EPS` (a track shorter than the video is
  aligned at its end, paused).

Seeking a sidecar *to* a moving playhead lands it behind by its own seek latency, so a playing claim
uses a **rendezvous** instead of chasing: the sidecar is paused and sought to
`T = playheadTime + lead * rate`, and the executor starts it (`play`) when the video playhead reaches
`T` (timer from `(T - playhead) / rate`, re-armed from the next snapshot). `lead` starts at 0.15 s and
adapts from the shortfall measured on a failed clear, within a cap. A claim that misses the clearing
rule after starting retries with a larger lead; after `MAX_ALIGN_RETRIES` it reports and rolls back
(see rollback below). Drift correction (`DRIFT_TRIGGER`, separate from the clearing tolerance) only
issues a claim to an element that has **no** outstanding claim, so a slow seek can never livelock it.

## Vocabulary

**State**

- `mode`: `"direct" | "muted" | "sidecars"`; `userMuted: boolean`; `volume: number`.
- `transport`: `{ playing, rate, ended, videoSeeking, seekTarget }`. `videoSeeking` is set
  **synchronously** by `videoSeekStart` before any code assigns `video.currentTime`, and cleared by
  `videoSeeked`. No internal pause exists; the video is never paused for a handover.
- `instances`: map `key -> { trackId, requestId, path, role: "pending" | "active" | "retiring",
  ready, alignment, playRejected }`. `key` is an opaque executor-issued id, unique for the page
  lifetime; a duplicate key is rejected and reported.
- `alignment`: `null` (aligned) or `{ claimId, phase: "parked" | "rendezvous" | "verifying", target,
  lead, retries, timedOut }`.
- `prep`: the folded preview queue: `{ inFlight: null | { requestId, trackIds }, desired: null |
  { requestId, trackIds } }`. Preparation stays single-flight (the Rust side reuses deterministic temp
  paths and prunes its cache by `protectedPreviewPaths`), and the latest desired selection coalesces.
- `request`: `null` or `{ id, trackIds, phase: "preparing" | "aligning" }`; ids are monotonic and only
  the current one exists.
- `lastGood`: the selection to fall back to (track ids plus mode) when a request fails.

**Events (inputs)**

- Selection: `selectTracks(trackIds)` (the reducer decides direct/muted/sidecars and whether the
  selection equals the active set, which cancels any pending request), `requestFailed(id, kind,
  error)` with `kind` in `"ffmpeg-missing" | "error"`.
- Lifecycle: `prepareFinished(requestId, [{ key, trackId, path }])`, `instanceReady(key)`,
  `instanceFailed(key, error)`, `playRejected(key, error)`.
- Observation: `snapshot(key, …)`, taken by the executor on the element's own `seeking`/`seeked`/
  `playing`/`timeupdate`, on the video's `seeked`, and on timers.
- Transport: `videoSeekStart(target)` (dispatched synchronously by every code path that assigns
  `video.currentTime`: `seekTo`, the chained `seekedDecision` correction, metadata resume), `videoSeeked`,
  `videoPlay`, `videoPause`, `videoRate(rate)`, `videoEnded`, `driftTick`.
- Source: `sourceChanged` (new clip, released source, rename restore, group advance). It resets
  `transport.playing` (assigning `src` does not reliably fire `pause`), disposes every instance and
  cancels the request. The initial source settlement must not issue claims (PR #109's guard:
  `sidecarRealignmentForced` stays the gate).
- Output: `setVolume(volume)`, `setUserMuted(muted)`.
- Timers: `alignmentTimer(key, claimId, kind)`; a timer whose `claimId` is not the live claim is a no-op.

**Commands (outputs)**

`seek(key, time)`, `play(key)`, `pause(key)`, `setRate(key, rate)`, `dispose(key)`,
`startPrepare(requestId, trackIds, protectedPaths)` where `protectedPaths` covers **active and
pending** paths, `armTimer(key, claimId, kind, ms)`, `report(kind, detail)` (status line, warnings,
the FFmpeg install action, checkbox rollback). Mute and volume are not commands; they come from
`audioOutputMap(state)` in phases 1 and 3.

**Derived queries:** `audioOutputMap(state)` (video and every sidecar), `hasOutstanding(state, key)`,
`isPromotable(state)`, `auditEntry(prev, next, key)`.

**Transport fan-out:** `videoSeekStart` claims **every ready instance, active and pending**, and pauses
them; `videoSeeked` starts their alignment (park, then rendezvous if playing). `videoPlay`/`videoPause`/
`videoRate` apply to active and ready pending instances alike, so a pending set follows the user while
it waits.

**Promotion:** when every pending instance of the current request is `ready` with no outstanding claim,
the reducer atomically makes them `active`, makes the previous active set `retiring` (muted in phase 1,
then `dispose`) and clears `request`. A scrub mid-switch re-claims the pending set, so a half-aligned
set cannot promote.

**Rollback:** a failed or timed-out **pending** request keeps the active set and reverts the checkboxes
to `lastGood` (`report`). A failed **active** set (alignment exhausted, play rejected after retry) falls
back to `direct` mode. `ffmpeg-missing` reverts the checkboxes and reports the install action, which
re-issues `selectTracks` when done. Selecting `direct`/`muted` disposes the active set and cancels the
request.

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
      and 3. Contract tests: no other `.muted =`; phase order; no await inside the executor. Port the
      July gate script and fix its seven recorded harness defects. In this slice nothing is ever
      "outstanding", so the audit cannot see D1: the **sampler stays the negative control** and must
      still fail on D1.
- [ ] **Slice 1: reposition (D1, D2).** `videoSeekStart`/`videoSeeked`, claims for active instances,
      paused clearing, volume/user mute cannot unmute an outstanding element or one whose video is
      seeking. The audit gate goes live and must catch a mutant that skips the claim.
- [ ] **Slice 2: playing convergence and drift.** Rendezvous, lead adaptation, retries and rollback to
      `direct` for an active set; drift claims only for unclaimed elements; `playRejected`; exhausted
      tracks. Measure seek latency and tune `PLAYING_CLEAR_TOL`, the initial lead and `DRIFT_TRIGGER`.
- [ ] **Slice 3: requests, preparation and promotion (D3, D4).** Fold the preview queue into `prep`;
      `selectTracks` through promotion replaces `activatePreparedReviewAudioSidecars`; pending
      instances follow transport; pending rollback and the FFmpeg-missing path; `sourceChanged`.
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
