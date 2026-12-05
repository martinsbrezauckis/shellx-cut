import assert from 'node:assert/strict'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { RecordingLiveControls } from '../src/panels/Record/RecordingLiveControls'
import { clockAfterPauseChange, limitSecondsLeft, recordedMs, startRecordingClock } from '../src/panels/Record/recordingClock'
import { RecordingPauseControlLifetime, boundaryAfterStatus, recordingPauseAcknowledgedLine, recordingTakePause } from '../src/panels/Record/recordingPause'

const engineStatus = { capture_id: 'capture-a', terminal: false,
  pause: { enabled: true, state: 'paused', reason: null } }
assert.deepEqual(recordingTakePause(engineStatus, 'capture-a'),
  { enabled: true, state: 'paused', settings: undefined, message: 'Paused. Resume to continue recording.' })
for (const state of ['recording', 'paused']) {
  const withStreams = (selected_streams: string[]) => ({
    ...engineStatus, pause: { ...engineStatus.pause, state, selected_streams },
  })
  assert.equal(recordingTakePause(withStreams(['screen_video', 'camera_video']), 'capture-a')?.videoStreams, 'screen_and_camera')
  assert.equal(recordingTakePause(withStreams(['screen_video']), 'capture-a')?.videoStreams, 'screen')
  assert.equal(recordingTakePause(withStreams(['microphone_audio', 'camera_video']), 'capture-a')?.videoStreams, 'camera')
}
const pausedSettings = {
  revision: 3, camera_change_allowed: true, screen_ended: false, portal_choice_available: true, camera_only_available: true,
}
assert.deepEqual(recordingTakePause({ ...engineStatus, pause: { ...engineStatus.pause, settings: pausedSettings } }, 'capture-a')?.settings,
  { revision: 3, cameraChangeAllowed: true, screenEnded: false, portalChoiceAvailable: true, cameraOnlyAvailable: true })
assert.equal(recordingTakePause({ ...engineStatus, pause: { ...engineStatus.pause, settings: { ...pausedSettings, revision: -1 } } }, 'capture-a')?.settings,
  undefined, 'invalid settings cannot unlock paused controls')
assert.equal(recordingTakePause(engineStatus, 'capture-b'), null, 'another take cannot provide live pause facts')
assert.equal(recordingTakePause({ ...engineStatus, terminal: true }, 'capture-a'), null)
assert.equal(recordingTakePause({ ...engineStatus, pause: { enabled: true, state: 'unknown' } }, 'capture-a'), null)
assert.equal(recordingTakePause({ capture_id: 'capture-a' }, 'capture-a'), null, 'missing engine facts are never guessed from a form')
const reason = 'The native recorder cannot pause this take.'
assert.deepEqual(recordingTakePause({ ...engineStatus, pause: { enabled: false, state: 'unavailable', reason } }, 'capture-a'),
  { enabled: false, state: 'idle', message: 'The recorder cannot pause this take.' })

// A paused take says the time as minutes:seconds and what to do next, in words a
// person uses: no milliseconds and no word about the engine's journal.
const pausedLine = recordingPauseAcknowledgedLine('paused', 47_021)
assert.equal(pausedLine, 'Paused at 0:47. Resume to continue recording.')
assert.equal(recordingPauseAcknowledgedLine('paused', 5_000_000), 'Paused at 83:20. Resume to continue recording.')
assert.equal(recordingPauseAcknowledgedLine('paused', 0), 'Paused at 0:00. Resume to continue recording.')
assert.equal(recordingPauseAcknowledgedLine('paused', -5), 'Paused at 0:00. Resume to continue recording.')
assert.equal(recordingPauseAcknowledgedLine('recording', 47_021), 'Recording resumed at 0:47.')
for (const sentence of [pausedLine, recordingPauseAcknowledgedLine('recording', 125_999),
  recordingTakePause(engineStatus, 'capture-a')!.message]) {
  assert.doesNotMatch(sentence, /journal|durable|acknowledg|\bms\b|millisecond/i, `plain words: ${sentence}`)
}
assert.match(pausedLine, /\d+:\d{2}\./, 'the time is minutes:seconds')

// The timer counts the recorded time, which stands still while the take is paused.
{
  const T0 = 1_000_000
  let clock = startRecordingClock(T0)
  assert.equal(recordedMs(clock, T0 + 5_000), 5_000)
  // Pause confirmed by the recorder at 5.02 s of the take: the clock stands still on that figure.
  const paused = { state: 'paused' as const, ms: 5_020, at: T0 + 5_050 }
  clock = clockAfterPauseChange(clock, 'pausing', null, T0 + 5_000)
  assert.equal(recordedMs(clock, T0 + 5_030), 5_030, 'still counting while the pause is being sealed')
  clock = clockAfterPauseChange(clock, 'paused', paused, T0 + 5_050)
  const first = recordedMs(clock, T0 + 6_000)
  const second = recordedMs(clock, T0 + 600_000)
  assert.equal(first, 5_020, 'the engine\'s recorded time at the pause')
  assert.equal(second, first, 'ten minutes of pause add nothing')
  assert.equal(recordedMs(clockAfterPauseChange(clock, 'paused', paused, T0 + 9_000), T0 + 9_500), 5_020, 'applying the same state again changes nothing')
  assert.equal(recordedMs(clockAfterPauseChange(clock, 'resuming', paused, T0 + 70_000), T0 + 71_000), 5_020, 'stays still until Resume is confirmed')
  // Resume confirmed at the same recorded time: it counts on from there, not from the wall-clock start.
  const resumed = { state: 'recording' as const, ms: 5_020, at: T0 + 600_000 }
  clock = clockAfterPauseChange(clock, 'recording', resumed, T0 + 600_000)
  assert.equal(recordedMs(clock, T0 + 603_000), 8_020)
  // A status poll alone (reload, or another client paused): stands still on the count so far.
  let polled = clockAfterPauseChange(startRecordingClock(T0), 'paused', null, T0 + 7_000)
  assert.equal(recordedMs(polled, T0 + 7_000), 7_000)
  assert.equal(recordedMs(polled, T0 + 90_000), 7_000)
  polled = clockAfterPauseChange(polled, 'recording', null, T0 + 90_000)
  assert.equal(recordedMs(polled, T0 + 92_000), 9_000)
  // Without pause facts the clock keeps counting.
  assert.equal(recordedMs(clockAfterPauseChange(startRecordingClock(T0), 'idle', null, T0 + 3_000), T0 + 4_000), 4_000)
  // The time limit counts recorded time only (pause time excluded), so the seconds left hold during a pause
  // while the timer stands still and resume counting down when recording continues: 30 s limit, paused at 5.02 s.
  const activeClock = startRecordingClock(T0)
  assert.equal(limitSecondsLeft(30_000, activeClock, T0 + 4_100), 26)
  const pausedAt5 = clockAfterPauseChange(activeClock, 'paused', paused, T0 + 5_050)
  assert.equal(recordedMs(pausedAt5, T0 + 20_000), 5_020, 'while the recorded time stands still')
  assert.equal(limitSecondsLeft(30_000, pausedAt5, T0 + 20_000), 25, 'paused time does not count against the length limit')
  assert.equal(limitSecondsLeft(30_000, pausedAt5, T0 + 120_000), 25, 'a long pause still preserves remaining recorded time')
  const resumedFrom5 = clockAfterPauseChange(pausedAt5, 'recording', null, T0 + 20_000)
  assert.equal(limitSecondsLeft(30_000, resumedFrom5, T0 + 25_000), 20, 'the limit resumes from recorded time')
  assert.equal(limitSecondsLeft(10_000, activeClock, T0 + 12_000), 0)
  assert.equal(limitSecondsLeft(10_000, activeClock, T0 - 500), 10, 'a clock step back never adds seconds')
  // The last acknowledgement is outdated by a poll that shows the opposite state.
  assert.equal(boundaryAfterStatus(paused, 'recording'), null)
  assert.equal(boundaryAfterStatus(resumed, 'paused'), null)
  assert.equal(boundaryAfterStatus(paused, 'paused'), paused)
  assert.equal(boundaryAfterStatus(paused, 'resuming'), paused)
  assert.equal(boundaryAfterStatus(null, 'paused'), null)
}

// The live box under the preview: a paused take says "Paused" with a pause mark and not the red recording dot.
{
  const live = (pauseState: 'recording' | 'paused' | 'resuming' | 'pausing' | 'unknown', markerConfirmation: string | null = null) => renderToStaticMarkup(createElement(RecordingLiveControls, {
    elapsed: '0:05', sceneName: 'Screen', audioMeters: null, captureSafety: null,
    pauseCapability: { supported: true, detail: '', incompatible: [] }, pauseEnabled: true, pauseState, pauseMessage: '',
    markerPending: false, markerConfirmation, stopRetry: false, onMarker: () => undefined, onPauseControl: () => undefined, onStop: () => undefined,
  }))
  const running = live('recording')
  assert.match(running, /rec__hud-dot/)
  assert.match(running, /<small>Recording · Screen<\/small>/)
  assert.doesNotMatch(running, /Paused|rec__hud-pause|data-cut-rec-marker-feedback/)
  assert.match(live('recording', 'Marker added at 0:12'), /data-cut-rec-marker-feedback[^>]*>Marker added at 0:12</)
  const paused = live('paused')
  assert.match(paused, /<small>Paused · Screen<\/small>/)
  assert.match(paused, /rec__hud-pause/)
  assert.doesNotMatch(paused, /rec__hud-dot|Recording · Screen/)
  assert.match(paused, /data-cut-rec-hud="true"/, 'machine-readable attribute kept')
  assert.match(paused, /<strong data-cut-rec-elapsed="true">0:05<\/strong>/)
  for (const state of ['resuming', 'pausing', 'unknown'] as const) {
    const html = live(state)
    assert.match(html, /rec-live-controls__state--neutral/, 'an uncertain state must not use the red recording indicator')
    assert.match(html, state === 'unknown' ? /Recording state unknown/ : /Checking recording/)
    assert.doesNotMatch(html, /rec__hud-pause|rec__hud-dot|(?:Paused|Recording) · Screen/)
  }
}

const lifetime = new RecordingPauseControlLifetime()
lifetime.replaceCapture('capture-a')
const delayedA = lifetime.begin('capture-a')
assert.ok(delayedA, 'A may issue one control while it is the acknowledged capture')

// B starts before A's response arrives. Its state is authoritative, and A must
// never be allowed to write Pause/Resume acknowledgement text over it.
lifetime.replaceCapture('capture-b')
const controlB = lifetime.begin('capture-b')
assert.ok(controlB, 'B receives its own control generation')
assert.equal(lifetime.isCurrent(delayedA), false, 'a delayed A response is stale after B replaces capture ownership')
assert.equal(lifetime.isCurrent(controlB), true, 'the current B response remains eligible to update the UI')

lifetime.clearCapture()
assert.equal(lifetime.isCurrent(controlB), false, 'finalization clears B before a delayed acknowledgement can write')
lifetime.replaceCapture('capture-c')
const controlC = lifetime.begin('capture-c')
assert.ok(controlC)
lifetime.unmount()
assert.equal(lifetime.isCurrent(controlC), false, 'unmount invalidates an outstanding response before React state writes')

console.log('PASS recording pause capture lifetime rejects delayed A after capture B')
