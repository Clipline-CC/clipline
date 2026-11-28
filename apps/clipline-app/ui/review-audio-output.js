// Review audio output executor (plan 2026-11-29-review-audio-alignment, #110).
//
// `PlayerCore.audioOutputReduce` decides what the video and every review audio
// sidecar should output; this file applies each transition to the DOM and is the
// only code that writes `muted` (a contract test enforces it). Every transition is
// applied synchronously, in one task, in three phases:
//   1. mute every element whose new output is muted (and any element the reducer no
//      longer knows about),
//   2. run the reducer's commands (dispose, report),
//   3. unmute every element whose new output is audible.
// It holds no decision logic of its own.

var reviewAudioOutputState = PlayerCore.createAudioOutputState();
var reviewAudioElements = new Map();
var reviewAudioElementSeq = 0;
// Set to an array (from DevTools or the alignment gate) to record every `muted`
// write with its context; null in normal use.
var reviewAudioAuditLog = null;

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

function disposeReviewAudioElement(key) {
  const element = reviewAudioElements.get(key);
  if (!element) return;
  reviewAudioElements.delete(key);
  element.pause();
  element.removeAttribute("src");
  element.load();
}

function runReviewAudioOutputCommands(commands) {
  for (const command of commands) {
    if (command.type === "dispose") {
      disposeReviewAudioElement(command.key);
    } else if (command.type === "report") {
      console.warn(`review audio output: ${command.detail}`);
    }
  }
}

function dispatchReviewAudioOutput(event) {
  const transition = PlayerCore.audioOutputReduce(reviewAudioOutputState, event);
  reviewAudioOutputState = transition.state;
  const map = PlayerCore.audioOutputMap(reviewAudioOutputState);
  applyReviewAudioOutputPhase(map, "mute", event.type);
  runReviewAudioOutputCommands(transition.commands);
  applyReviewAudioOutputPhase(map, "unmute", event.type);
  return transition;
}

// Creates a sidecar element, silent before it has a source, and registers it with
// the reducer as pending. Returns its opaque key and the element.
function createReviewAudioElement(trackId, path) {
  const key = `sidecar-${++reviewAudioElementSeq}`;
  const element = new Audio();
  element.muted = true;
  element.preload = "auto";
  reviewAudioElements.set(key, element);
  dispatchReviewAudioOutput({ type: "register", key, trackId, path });
  element.src = convertFileSrc(path);
  return { key, element };
}
