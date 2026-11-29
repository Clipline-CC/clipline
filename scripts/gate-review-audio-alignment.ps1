<#
.SYNOPSIS
    Gate: no review audio sidecar may be audible while it is out of alignment.

.DESCRIPTION
    Asserts and exits non-zero (plan docs/superpowers/plans/2026-11-29-review-audio-alignment.md,
    issue #110). It drives the real review player through Chrome DevTools Protocol: the track
    selector checkboxes, the play control, genuine mouse clicks on the timeline and the volume
    slider, during playback and across sidecar switches.

    Two independent sources of evidence:
      * the in-page sampler polls every registered sidecar (active and pending) and records any
        sample with `muted === false` while `seeking === true`. Polling can miss a short window,
        so the sampler can prove a violation but never the absence of one;
      * the writer's audit log (`reviewAudioAuditLog`) records every `muted` write with its
        context, so it is exhaustive over writes. A write that unmutes an element while it is
        seeking, with an outstanding alignment claim, while the video is seeking, outside the
        active set or sidecar mode, or because a timer fired, is a violation.

    Silence fails: a CDP protocol error, a page exception, a missing result, a clip without two
    audio tracks, a track switch that never reaches sidecar mode, or playback that never starts
    are failures, never vacuous passes.

    Slices 1-3 fix D1-D4: scrubs, volume changes and track switches (overlapping ones included)
    never unmute a seeking or unaligned sidecar, so on the fixed code the gate must PASS.

.PARAMETER Mutant
    SkipClaim wraps the reducer in the page so it never holds an alignment claim on an active
    sidecar. The gate must FAIL with it, in the audit, not at setup; a gate that passes a reducer
    which skips the claim proves nothing.

.PARAMETER Exe
    clipline-app.exe to launch with DevTools enabled. Omit with -Attach to use a running instance.

.PARAMETER Attach
    Attach to an already running Clipline that exposes DevTools on -DebugPort.

.PARAMETER ClipPath
    Clip to exercise. Defaults to the smallest clip with at least two audio tracks.
#>
param(
    [string]$Exe,
    [switch]$Attach,
    [int]$DebugPort = 9222,
    [int]$SampleMs = 4,
    [string]$ClipPath,
    [ValidateSet('', 'SkipClaim')]
    [string]$Mutant = ''
)

$ErrorActionPreference = 'Stop'
$script:failures = New-Object System.Collections.Generic.List[string]
function Fail([string]$message) { $script:failures.Add($message); Write-Host "  FAIL  $message" }
function Pass([string]$message) { Write-Host "  ok    $message" }

# --- CDP -----------------------------------------------------------------------------------
$script:pageWs = $null
$script:cdpId = 0

function Get-CliplinePageWs {
    try { $targets = Invoke-RestMethod "http://127.0.0.1:$DebugPort/json/list" -TimeoutSec 5 }
    catch { throw "CDP unreachable on port ${DebugPort}: $_" }
    $page = $targets | Where-Object { $_.type -eq 'page' -and $_.url -like 'http://tauri.localhost*' } |
        Select-Object -First 1
    if (-not $page) { throw "no Clipline page on port $DebugPort" }
    return $page.webSocketDebuggerUrl
}

# Sends one CDP command and returns its `result`. Protocol errors, page exceptions and missing
# results all throw: the gate never treats an empty answer as a pass.
function Invoke-Cdp([string]$method, [hashtable]$params = @{}) {
    if (-not $script:pageWs) { $script:pageWs = Get-CliplinePageWs }
    $socket = New-Object System.Net.WebSockets.ClientWebSocket
    $token = [System.Threading.CancellationToken]::None
    try {
        if (-not $socket.ConnectAsync([Uri]$script:pageWs, $token).Wait(5000)) { throw "CDP connect timed out" }
        $script:cdpId += 1
        $id = $script:cdpId
        $json = @{ id = $id; method = $method; params = $params } | ConvertTo-Json -Depth 8 -Compress
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($json)
        $segment = New-Object System.ArraySegment[byte] -ArgumentList @(, $bytes)
        if (-not $socket.SendAsync($segment, 'Text', $true, $token).Wait(5000)) { throw "CDP send timed out" }
        $buffer = New-Object byte[] 1048576
        while ($true) {
            $text = New-Object System.Text.StringBuilder
            do {
                $receive = $socket.ReceiveAsync((New-Object System.ArraySegment[byte] -ArgumentList @(, $buffer)), $token)
                if (-not $receive.Wait(30000)) { throw "CDP receive timed out for $method" }
                [void]$text.Append([System.Text.Encoding]::UTF8.GetString($buffer, 0, $receive.Result.Count))
            } while (-not $receive.Result.EndOfMessage)
            $message = $text.ToString() | ConvertFrom-Json
            if ($message.id -ne $id) { continue } # an event; not our answer
            if ($message.error) { throw "CDP protocol error for ${method}: $($message.error | ConvertTo-Json -Compress)" }
            if ($null -eq $message.result) { throw "CDP returned no result for $method" }
            return $message.result
        }
    } finally { $socket.Dispose() }
}

function Invoke-Page([string]$expression) {
    $result = Invoke-Cdp 'Runtime.evaluate' @{ expression = $expression; awaitPromise = $true; returnByValue = $true }
    if ($result.exceptionDetails) {
        throw "page threw evaluating: $expression`n$($result.exceptionDetails | ConvertTo-Json -Depth 6 -Compress)"
    }
    if ($null -eq $result.result) { throw "page returned no value for: $expression" }
    return $result.result.value
}

function Wait-Page([string]$condition, [int]$timeoutMs, [string]$what) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        if ((Invoke-Page "Boolean($condition)") -eq $true) { return $true }
        Start-Sleep -Milliseconds 100
    }
    Fail "timed out waiting for $what"
    return $false
}

# A genuine mouse click at a fraction of an element's width (Input.dispatchMouseEvent).
function Invoke-ElementClick([string]$elementId, [double]$fraction) {
    $rect = Invoke-Page "(() => { const r = document.getElementById('$elementId').getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; })()"
    if (-not $rect -or $rect.w -le 0) { throw "#$elementId has no size; the review player is not showing" }
    $x = [double]$rect.x + [double]$rect.w * $fraction
    $y = [double]$rect.y + [double]$rect.h / 2
    foreach ($type in 'mouseMoved', 'mousePressed', 'mouseReleased') {
        $params = @{ type = $type; x = $x; y = $y; button = 'left'; buttons = 1; clickCount = 1 }
        if ($type -eq 'mouseMoved') { $params.buttons = 0 }
        if ($type -eq 'mouseReleased') { $params.buttons = 0 }
        Invoke-Cdp 'Input.dispatchMouseEvent' $params | Out-Null
    }
}

# --- In-page instrumentation ------------------------------------------------------------------
$INSTALL = @"
(() => {
  if (window.__alignmentGate) window.__alignmentGate.stop();
  const gate = { samples: 0, violations: [], errors: [], timer: 0, started: performance.now() };
  const realReduce = PlayerCore.audioOutputReduce;
  if ('$Mutant' === 'SkipClaim') {
    PlayerCore.audioOutputReduce = (state, event) => {
      const out = realReduce(state, event);
      // Active sidecars only: prepared ones must still settle, or the mutant would fail
      // at setup (never promoting) instead of in the scrub audit it exists to test.
      for (const instance of Object.values(out.state.instances)) {
        if (instance.role === 'active') instance.alignment = null;
      }
      return out;
    };
  }
  const onError = (event) => gate.errors.push('error: ' + (event.message || String(event.error)));
  const onRejection = (event) => gate.errors.push('unhandledrejection: ' + String(event.reason && (event.reason.stack || event.reason)));
  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onRejection);
  gate.timer = window.setInterval(() => {
    gate.samples += 1;
    for (const [key, element] of reviewAudioElements) {
      if (element.muted === false && element.seeking === true) {
        const instance = reviewAudioOutputState.instances[key];
        gate.violations.push({
          ms: Math.round(performance.now() - gate.started), at: performance.now(), key,
          role: instance ? instance.role : 'unregistered',
          t: Math.round(element.currentTime * 1000) / 1000, mode: reviewAudioOutputState.mode,
        });
      }
    }
  }, $SampleMs);
  gate.stop = () => {
    PlayerCore.audioOutputReduce = realReduce;
    window.clearInterval(gate.timer);
    window.removeEventListener('error', onError);
    window.removeEventListener('unhandledrejection', onRejection);
  };
  window.__alignmentGate = gate;
  reviewAudioAuditLog = [];
  return 'installed';
})()
"@

# --- Launch or attach -----------------------------------------------------------------------
$process = $null
if (-not $Attach) {
    if (-not $Exe) { throw "pass -Exe <clipline-app.exe> or -Attach" }
    Get-Process clipline-app -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 700
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$DebugPort"
    $process = Start-Process -FilePath $Exe -PassThru
    $deadline = [DateTime]::UtcNow.AddSeconds(40)
    while ([DateTime]::UtcNow -lt $deadline) {
        try { $script:pageWs = Get-CliplinePageWs; break } catch { Start-Sleep -Milliseconds 500 }
    }
    if (-not $script:pageWs) { throw "Clipline never exposed a DevTools page" }
    Start-Sleep -Seconds 4
}

$exitCode = 1
try {
    Write-Host "gate: review audio alignment$(if ($Mutant) { " (mutant: $Mutant, must FAIL)" })"

    # --- Pick and open a clip with at least two audio tracks ---------------------------------
    $pick = if ($ClipPath) { ($ClipPath | ConvertTo-Json -Compress) } else { 'null' }
    $clip = Invoke-Page @"
(async () => {
  const clips = (await invoke('list_clips')).clips;
  const wanted = $pick;
  const candidates = clips.filter((c) => clipAudioTracks(c).length >= 2 && (!wanted || c.path === wanted));
  candidates.sort((a, b) => (a.size_mb || 0) - (b.size_mb || 0));
  const clip = candidates[0];
  if (!clip) return { error: 'no clip with at least two audio tracks' };
  openClip(clip);
  const tracks = clipAudioTracks(clip);
  return { path: clip.path, tracks: tracks.map((t) => t.id), direct: PlayerCore.directPlaybackAudioTrackIds(tracks) };
})()
"@
    if ($clip.error) { Fail $clip.error; throw "setup failed" }
    Pass "opened $($clip.path) ($($clip.tracks -join ', '))"
    if (-not (Wait-Page "currentClip && currentClip.path === $($clip.path | ConvertTo-Json -Compress) && video.readyState >= 2" 15000 'the clip to load')) { throw "setup failed" }
    Invoke-Page "document.getElementById('audio-track-panel').open = true" | Out-Null
    Invoke-Page $INSTALL | Out-Null

    # Selects exactly $ids through the real checkboxes and waits for the player to apply it.
    # Returns 'sidecars' or 'direct' (the mode it settled in), or a failure string.
    function Select-Tracks([string[]]$ids) {
        $idsJson = ConvertTo-Json @($ids) -Compress
        $clicked = Invoke-Page @"
(() => {
  const want = new Set($idsJson);
  let clicks = 0;
  for (const input of document.querySelectorAll('#audio-track-list input[data-track-id]')) {
    if (input.checked !== want.has(input.dataset.trackId)) { input.click(); clicks += 1; }
  }
  return clicks;
})()
"@
        $settled = Wait-Page "JSON.stringify([...currentReviewAudioTrackIds].sort()) === JSON.stringify($idsJson.slice().sort()) && JSON.stringify([...selectedAudioTrackIds].sort()) === JSON.stringify($idsJson.slice().sort())" 15000 "selection $idsJson to apply"
        if (-not $settled) { return "never applied ($clicked clicks)" }
        return (Invoke-Page 'reviewAudioOutputState.mode')
    }

    # --- Exercise 1: enter sidecar mode with every track ------------------------------------
    $all = @($clip.tracks)
    $mode = Select-Tracks $all
    if ($mode -ne 'sidecars') { Fail "selecting every track did not enter sidecar mode ($mode)"; throw "setup failed" }
    $active = [int](Invoke-Page "Object.values(reviewAudioOutputState.instances).filter((i) => i.role === 'active').length")
    if ($active -lt 2) { Fail "sidecar mode with $active active sidecars: the gate would measure too little"; throw "setup failed" }
    Pass "sidecar mode with $active active sidecars"

    # --- Exercise 2: play through the real control --------------------------------------------
    if ((Invoke-Page 'video.paused') -eq $true) { Invoke-Page "document.getElementById('play-toggle').click(), true" | Out-Null }
    if (Wait-Page '!video.paused && video.currentTime > 0' 8000 'playback to start') { Pass 'playing via the play control' }
    $desiredPlaying = $true

    # --- Exercise 3: scrub during playback with genuine mouse clicks --------------------------
    $scrubbed = 0
    foreach ($fraction in 0.25, 0.6, 0.4, 0.75, 0.3) {
        $before = [double](Invoke-Page 'video.currentTime')
        Invoke-ElementClick 'timeline' $fraction
        Start-Sleep -Milliseconds 650
        $after = [double](Invoke-Page 'reviewPlayheadTime()')
        if ([math]::Abs($after - $before) -gt 0.5) { $scrubbed += 1 }
    }
    if ($scrubbed -ge 4) { Pass "scrubbed $scrubbed times during playback" } else { Fail "only $scrubbed of 5 timeline clicks moved the playhead" }

    # --- Exercise 4: volume change during a scrub ---------------------------------------------
    # Separate CDP commands cannot guarantee a seek is still in flight, so the seek and the
    # volume change happen in one task, and the gate checks a claim was outstanding then.
    $midSeek = Invoke-Page @"
(() => {
  seekTo(clipDuration() * 0.5);
  const claimed = reviewAudioOutputState.transport.videoSeeking
    || Object.values(reviewAudioOutputState.instances).some((i) => i.role === 'active' && i.alignment);
  const s = document.getElementById('volume-slider');
  s.value = '0.6';
  s.dispatchEvent(new Event('input', { bubbles: true }));
  return claimed;
})()
"@
    Start-Sleep -Milliseconds 600
    if ($midSeek -ne $true) { Fail 'the volume change did not land while a seek was outstanding' }
    elseif ([double](Invoke-Page 'reviewAudioVolume') -eq 0.6) { Pass 'volume changed while the seek was outstanding' }
    else { Fail 'the volume slider did not apply' }

    # --- Exercise 5: switch between two sidecar sets during playback --------------------------
    # A lone non-direct track always needs sidecars, so this is a sidecars -> sidecars switch.
    $direct = @($clip.direct)
    $subset = @($all | Where-Object { $direct -notcontains $_ } | Select-Object -First 1)
    if ($subset.Count -eq 0) { Fail 'the clip has no track outside direct playback'; throw "setup failed" }
    $mode = Select-Tracks $subset
    if ($mode -eq 'sidecars') { Pass "switched to $($subset -join ', ') in sidecar mode" }
    else { Fail "$($subset -join ', ') alone did not play in sidecar mode ($mode)" }
    $mode = Select-Tracks $all
    if ($mode -eq 'sidecars') { Pass 'switched back to every track in sidecar mode' } else { Fail "switching back did not re-enter sidecar mode ($mode)" }
    Invoke-ElementClick 'timeline' 0.2
    Start-Sleep -Milliseconds 800

    # --- Exercise 5b: overlapping switches (D4) -----------------------------------------------
    # Four selections 40 ms apart, with a scrub in the middle, never waiting for one to apply:
    # every superseded request must be cancelled and only the last one may take effect.
    $subsetJson = ConvertTo-Json @($subset) -Compress
    $allJson = ConvertTo-Json @($all) -Compress
    Invoke-Page @"
(async () => {
  const pick = (ids) => {
    const want = new Set(ids);
    for (const input of document.querySelectorAll('#audio-track-list input[data-track-id]')) {
      if (input.checked !== want.has(input.dataset.trackId)) input.click();
    }
  };
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  pick($subsetJson); await wait(40);
  pick($allJson); await wait(40);
  seekTo(clipDuration() * 0.45); await wait(40);
  pick($subsetJson); await wait(40);
  pick($allJson);
  return true;
})()
"@ | Out-Null
    if ((Wait-Page "!reviewAudioOutputState.request && reviewAudioOutputState.mode === 'sidecars' && JSON.stringify([...currentReviewAudioTrackIds].sort()) === JSON.stringify($allJson.slice().sort())" 20000 'overlapping switches to settle on every track')) {
        Pass 'overlapping switches settled on the last selection'
    }
    $orphans = [int](Invoke-Page "[...reviewAudioElements.keys()].filter((k) => !reviewAudioOutputState.instances[k]).length")
    if ($orphans -eq 0) { Pass 'no superseded sidecar element left behind' } else { Fail "$orphans sidecar elements outlived their request" }

    # --- Exercise 6: pause through the real control -------------------------------------------
    Invoke-Page "document.getElementById('play-toggle').click(), true" | Out-Null
    $desiredPlaying = $false
    if (Wait-Page 'video.paused' 3000 'pause') { Pass 'paused via the play control' }

    # --- Exercise 7: scrub while paused -------------------------------------------------------
    $pausedScrubs = 0
    foreach ($fraction in 0.85, 0.15) {
        $before = [double](Invoke-Page 'reviewPlayheadTime()')
        Invoke-ElementClick 'timeline' $fraction
        Start-Sleep -Milliseconds 650
        if ([math]::Abs([double](Invoke-Page 'reviewPlayheadTime()') - $before) -gt 0.5) { $pausedScrubs += 1 }
    }
    if ($pausedScrubs -eq 2 -and (Invoke-Page 'video.paused') -eq $true) { Pass 'scrubbed twice while paused' }
    else { Fail "paused scrubs: $pausedScrubs of 2 moved the playhead, paused=$(Invoke-Page 'video.paused')" }

    # --- Terminal assertions -----------------------------------------------------------------
    $report = Invoke-Page @"
(() => {
  const gate = window.__alignmentGate;
  gate.stop();
  const audit = reviewAudioAuditLog || [];
  reviewAudioAuditLog = null;
  // Attribute each sampler hit to the unmute that preceded it: an element unmuted
  // legally and then seeked while audible would show a legal reason here.
  for (const v of gate.violations) {
    const last = audit.filter((e) => e.key === v.key && e.to === false && e.at <= v.at).pop();
    v.unmutedBy = last ? last.reason + (last.seeking ? ' (while seeking)' : '') : 'never unmuted';
  }
  return {
    samples: gate.samples,
    violations: gate.violations,
    errors: gate.errors,
    audit: audit.length,
    // An unmute is legal only for an active sidecar, in sidecar mode, not seeking.
    illegalUnmutes: audit.filter((e) => e.to === false && e.key !== 'video'
      && (e.seeking === true || e.role !== 'active' || e.mode !== 'sidecars'
        || e.outstanding === true || e.videoSeeking === true)),
    timerClearings: audit.filter((e) => e.to === false && /timer|timeout/i.test(e.reason)),
    selected: [...selectedAudioTrackIds].sort(),
    current: [...currentReviewAudioTrackIds].sort(),
    paused: video.paused,
  };
})()
"@
    Write-Host "  info  $($report.samples) samples, $($report.audit) audited writes"
    # Nothing measured is not a pass.
    if ([int]$report.samples -le 0) { Fail 'the sampler took no samples' }
    if ([int]$report.audit -le 0) { Fail 'the audit recorded no writes' }
    $requested = @($all | Sort-Object)
    if ((ConvertTo-Json @($report.selected) -Compress) -eq (ConvertTo-Json $requested -Compress) -and
        (ConvertTo-Json @($report.current) -Compress) -eq (ConvertTo-Json $requested -Compress)) {
        Pass 'final selection matches what the gate requested'
    } else {
        Fail "final selection $(ConvertTo-Json @($report.current) -Compress) differs from requested $(ConvertTo-Json $requested -Compress)"
    }
    if ([bool]$report.paused -eq (-not $desiredPlaying)) { Pass 'final playback state matches the request' } else { Fail 'final playback state differs from the request' }
    if (@($report.errors).Count -eq 0) { Pass 'no page errors or unhandled rejections' }
    else { Fail "page errors: $(@($report.errors) -join ' | ')" }
    if (@($report.timerClearings).Count -eq 0) { Pass 'no alignment cleared by a timer' }
    else { Fail "$(@($report.timerClearings).Count) unmutes came from a timer" }
    if (@($report.illegalUnmutes).Count -eq 0) { Pass 'audit: every sidecar unmute was legal' }
    else {
        $reasons = (@($report.illegalUnmutes) | Group-Object reason | ForEach-Object { "$($_.Name) x$($_.Count)" }) -join ', '
        Fail "audit: $(@($report.illegalUnmutes).Count) illegal sidecar unmutes ($reasons), first: $(@($report.illegalUnmutes)[0] | ConvertTo-Json -Compress)"
    }
    $violations = @($report.violations)
    if ($violations.Count -eq 0) { Pass 'sampler: no sidecar observed audible while seeking' }
    else {
        $keys = ($violations | ForEach-Object { $_.key } | Sort-Object -Unique) -join ', '
        $causes = ($violations | Group-Object unmutedBy | ForEach-Object { "$($_.Name) x$($_.Count)" }) -join ', '
        Fail "sampler: $($violations.Count) samples with a sidecar audible while seeking ($keys; unmuted by $causes), first: $($violations[0] | ConvertTo-Json -Compress)"
    }

    $exitCode = if ($script:failures.Count -eq 0) { 0 } else { 1 }
} catch {
    Write-Host "  FAIL  $_"
    $exitCode = 1
} finally {
    if ($process) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
}

if ($exitCode -eq 0) { Write-Host "gate: PASS" } else { Write-Host "gate: FAIL ($($script:failures.Count) failures)" }
exit $exitCode
