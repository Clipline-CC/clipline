// Review audio output executor (plan 2026-11-29-review-audio-alignment, #110).
//
// `PlayerCore.audioOutputReduce` decides what the video and every review audio
// sidecar should output; this file applies each transition to the DOM and is the
// only code that writes `muted` (a contract test enforces it). Every transition is
// applied synchronously, in one task, in three phases:
//   1. mute every element whose new output is muted (and any element the reducer no
//      longer knows about),
//   2. run the reducer's commands (create, startPrepare, pause, seek, setRate,
//      play, dispose, report),
//   3. unmute every element whose new output is audible.
// Before the reducer sees an event, the executor attaches live samples of the video
// and of every sidecar, taken at apply time: after every earlier transition (and its
// seeks) has run, so any sample is evidence from after every earlier claim.
// A dispatch made while a transition is running (from a handler or a command) is
// queued and applied after it, so no transition ever runs against stale state, and
// the unmute phase runs only once nothing else is queued.
// It holds no decision logic of its own.

var reviewAudioOutputState = PlayerCore.createAudioOutputState();
// Element keys are issued by the reducer.
var reviewAudioElements = new Map();
var reviewAudioElementControllers = new WeakMap();
// Set to an array (from DevTools or the alignment gate) to record every `muted`
// write with its context; null in normal use.
var reviewAudioAuditLog = null;
var reviewAudioDispatchQueue = [];
var reviewAudioDispatching = false;

function writeReviewAudioMuted(key, element, muted, reason) {
  if (element.muted === muted) return;
  if (reviewAudioAuditLog) {
    reviewAudioAuditLog.push({
      ...PlayerCore.audioOutputAuditEntry(key, element.muted, muted, {
        reason,
        state: reviewAudioOutputState,
      }),
      at: performance.now(),
      seeking: element.seeking,
      paused: element.paused,
      currentTime: element.currentTime,
    });
  }
  element.muted = muted;
}

function applyReviewAudioOutputPhase(map, phase, reason) {
  const muting = phase === "mute";
  const apply = (key, element, output) => {
    // An element the reducer no longer knows about is muted, never unmuted.
    const muted = output ? output.muted : true;
    if (muted !== muting) return;
    if (output) element.volume = output.volume;
    writeReviewAudioMuted(key, element, muted, reason);
  };
  apply("video", video, map.video);
  for (const [key, element] of reviewAudioElements) {
    apply(key, element, map.sidecars[key]);
  }
}

function sampleReviewVideo() {
  return {
    playheadTime: reviewPlayheadTime(),
    seeking: video.seeking,
    paused: video.paused,
    rate: video.playbackRate,
    readyState: video.readyState,
    duration: video.duration,
    // Playback stops at the trim end only in simple trim mode.
    trimEnd: simpleTrimMode ? trimEnd : null,
    now: performance.now(),
  };
}

function sampleReviewAudioElements() {
  const sidecars = {};
  for (const [key, element] of reviewAudioElements) {
    sidecars[key] = {
      seeking: element.seeking,
      paused: element.paused,
      currentTime: element.currentTime,
      ended: element.ended,
      duration: element.duration,
      readyState: element.readyState,
    };
  }
  return sidecars;
}

// Set by the review player: receives the reducer's reports (a `rollback` reverts
// its bookkeeping and the checkboxes).
var onReviewAudioReport = null;

// A rejected play() goes back to the reducer, which ignores stale plays and our own
// aborts, retries once, then rolls back.
function playReviewAudioElement(key, element, playId) {
  Promise.resolve(element.play()).catch((error) => {
    dispatchReviewAudioOutput({
      type: "playRejected",
      key,
      playId,
      errorName: (error && error.name) || "Error",
    });
  });
}

function disposeReviewAudioElement(key) {
  const element = reviewAudioElements.get(key);
  if (!element) return;
  const controller = reviewAudioElementControllers.get(element);
  if (controller) controller.abort();
  reviewAudioElements.delete(key);
  element.pause();
  element.removeAttribute("src");
  element.load();
}

// Prepares a selection's sidecar files (single-flight: the reducer starts one only
// when none is in flight) and reports the result back to the reducer.
function startReviewAudioPrepare(command) {
  Promise.resolve(invoke("prepare_clip_audio_sidecars", {
    request: {
      path: command.clipPath,
      audioTrackIds: command.trackIds,
      protectedPreviewPaths: command.protectedPaths,
    },
  })).then((sidecars) => {
    dispatchReviewAudioOutput({
      type: "prepareFinished",
      requestId: command.requestId,
      files: (sidecars || []).map((sidecar) => ({ trackId: sidecar.audioTrackId, path: sidecar.path })),
    });
  }, (error) => {
    const message = String(error);
    dispatchReviewAudioOutput({
      type: "prepareFailed",
      requestId: command.requestId,
      kind: ffmpegRuntimeUnavailable(message) ? "ffmpeg-missing" : "error",
      error: message,
    });
  });
}

function runReviewAudioOutputCommands(commands) {
  for (const command of commands) {
    const element = command.key ? reviewAudioElements.get(command.key) : null;
    if (command.type === "create") {
      createReviewAudioElement(command.key, command.path);
    } else if (command.type === "startPrepare") {
      startReviewAudioPrepare(command);
    } else if (command.type === "dispose") {
      disposeReviewAudioElement(command.key);
    } else if (command.type === "pause") {
      if (element) element.pause();
    } else if (command.type === "seek") {
      if (element) {
        element.currentTime = command.time;
        // No seek started (nothing to seek): observe it now rather than wait for a
        // `seeked` that will not come. Queued, so it runs after this transition.
        if (!element.seeking) dispatchReviewAudioOutput({ type: "snapshot", key: command.key });
      }
    } else if (command.type === "setRate") {
      if (element) element.playbackRate = command.rate;
    } else if (command.type === "play") {
      if (element) playReviewAudioElement(command.key, element, command.playId);
    } else if (command.type === "report") {
      if (command.detail) console.warn(`review audio output: ${command.detail}`);
      if (typeof onReviewAudioReport === "function") onReviewAudioReport(command);
    }
  }
}

function applyReviewAudioTransition(event) {
  const observed = { ...event, video: sampleReviewVideo(), sidecars: sampleReviewAudioElements() };
  const transition = PlayerCore.audioOutputReduce(reviewAudioOutputState, observed);
  reviewAudioOutputState = transition.state;
  const map = PlayerCore.audioOutputMap(reviewAudioOutputState);
  applyReviewAudioOutputPhase(map, "mute", event.type);
  runReviewAudioOutputCommands(transition.commands);
  // A queued event will be applied next, against newer state; unmuting now could
  // briefly expose an element that event is about to mute.
  if (reviewAudioDispatchQueue.length === 0) {
    applyReviewAudioOutputPhase(map, "unmute", event.type);
  }
}

function dispatchReviewAudioOutput(event) {
  reviewAudioDispatchQueue.push(event);
  if (reviewAudioDispatching) return;
  reviewAudioDispatching = true;
  try {
    while (reviewAudioDispatchQueue.length > 0) {
      applyReviewAudioTransition(reviewAudioDispatchQueue.shift());
    }
  } finally {
    // A transition that threw must not leave events behind for an unrelated later
    // dispatch; anything it did not get to unmute stays muted, the safe direction.
    reviewAudioDispatchQueue.length = 0;
    reviewAudioDispatching = false;
  }
}

// Creates the element for a reducer-registered sidecar, silent before it has a
// source, with every listener attached before `src` so no event can be missed.
function createReviewAudioElement(key, path) {
  let src;
  try {
    src = convertFileSrc(path);
  } catch (error) {
    dispatchReviewAudioOutput({ type: "instanceFailed", key });
    return;
  }
  const element = new Audio();
  element.preload = "auto";
  element.muted = true;
  const controller = new AbortController();
  const { signal } = controller;
  element.addEventListener("canplay", () => {
    dispatchReviewAudioOutput({ type: "instanceReady", key, duration: element.duration });
  }, { once: true, signal });
  element.addEventListener("error", () => dispatchReviewAudioOutput({ type: "instanceFailed", key }), { signal });
  for (const type of ["seeked", "playing", "timeupdate"]) {
    element.addEventListener(type, () => dispatchReviewAudioOutput({ type: "snapshot", key }), { signal });
  }
  reviewAudioElementControllers.set(element, controller);
  reviewAudioElements.set(key, element);
  element.src = src;
}
