import assert from 'node:assert/strict'
import { playbackBindingKey, mediaTimingCapability, OverlayDriftTracker, liveOverlayTargetS } from '../src/panels/Preview/playbackClock'
import { activeVideo } from '../src/panels/Preview/model'
import { PlaybackHandoff, PlaybackSeekTracker, PlaybackSessionClock, MediaProgressMonitor, acceptPlaybackFrame, canStartPreviewMedia, nextPlaybackBoundaryMs, normalizePlayheadMs, playbackVideoKey } from '../src/panels/Preview/playbackClock'
import { shouldSeekMonitorAudio } from '../src/panels/Preview/audioSync'
import { resolveOverlays } from '../src/panels/Preview/composite'
import { previewPlaybackClockPosition } from '../src/panels/Preview/useVoiceoverPlayback'
import { runFreeRunClock, type FreeRunState } from '../src/panels/Preview/freeRunClock'
import { FakeVideo, Sim } from './lib/previewMediaSimulation'
// A base video callback can enable the 60 ms threshold on WebKitGTK
// even while overlay delivery is still irregular.
{
  const prior = mediaTimingCapability.frameCallbacks
  mediaTimingCapability.frameCallbacks = true
  const drift = new OverlayDriftTracker('run')
  const gtk = (offset: number, now: number) => drift.needsSeek(offset, 1, now, true, 'run')
  assert.equal(gtk(-85, 104), false, 'do not rewind for one late clock publication')
  assert.equal(gtk(-40, 145), false)
  assert.equal(gtk(67, 1350), false, 'brief lag at handback')
  assert.equal(gtk(-80, 1460), false, 'direction change restarts observation')
  assert.equal(gtk(-80, 1524), false)
  assert.equal(gtk(-80, 1556), true, 'persistent drift still seeks')
  assert.equal(gtk(270, 1600), true, 'large drift corrects immediately')
  assert.equal(drift.needsSeek(270, 1, 1605, true, 'run', 1600), false, 'do not chase automatic corrections')
  assert.equal(drift.needsSeek(85, 1, 1610, true, 'seek', 1600), true, 'explicit seek supersedes drift recovery')
  assert.equal(drift.needsSeek(85, 1, 1620, false, 'seek'), true, 'other engines keep precise sync')
  assert.equal(drift.needsSeek(85, 2, 1630, true, 'seek'), false, 'normalize drift to playback speed')
  // Two consecutive React commits 77 ms behind a decoder that is on time.
  const session = new PlaybackSessionClock(500, 0)
  const layer = { startMs: 500, durMs: 340, srcInMs: 1000, srcOutMs: 1680, speed: 2 }
  assert.equal(liveOverlayTargetS(layer, session.syncExternal(649, 0, 226)), 1.452)
  assert.equal(liveOverlayTargetS(layer, session.syncExternal(749, 0, 326)), 1.652)
  assert.equal(liveOverlayTargetS(layer, session.syncExternal(749, 0, 340)), null, 'past the cut')
  assert.equal(liveOverlayTargetS(layer, session.syncExternal(500, 1, 352)), 1, 'seek back to the cut')
  assert.equal(liveOverlayTargetS(layer, session.syncExternal(499, 2, 368)), null, 'seek before the layer')
  mediaTimingCapability.frameCallbacks = prior
}
const clip = (id: string, a: number, b: number, speed = 1) => ({ id, asset: 'a', src_in_ms: a, src_out_ms: b, speed })
const project: any = { assets: { a: { proxy: '/a.mp4' } }, tracks: [
  { id: 'v1', kind: 'video', clips: [clip('first', 0, 30000), {kind:'gap', duration_ms:30000}, clip('last', 60000, 90000)] },
  { id: 'v2', kind: 'video', clips: [{kind:'gap', duration_ms:30000}, clip('middle', 30000, 60000)] },
] }
assert.equal(activeVideo(project, 30000, new Set()), null)
assert.equal(resolveOverlays(project, 45000, 'v1', new Set()).overlays[0]?.clipId, 'middle')
const first = activeVideo(project, 29999, new Set())!
const last = activeVideo(project, 60000, new Set())!
assert.equal(playbackBindingKey(first, 0), playbackBindingKey({ ...first, clipId: 'piece', startMs: first.startMs + first.durMs, srcInMs: first.srcOutMs }, 0), 'continuous pieces share a clock binding')
assert.notEqual(playbackBindingKey(first, 0), playbackBindingKey(first, 1), 'a deck swap rebinds the clock')
assert.notEqual(playbackBindingKey(first, 0), playbackBindingKey({ ...first, srcInMs: first.srcInMs + 200 }, 0), 'a source jump rebinds the clock')
assert.equal(playbackBindingKey(null, null), null, 'a gap clears the clock binding')
assert.notEqual(playbackBindingKey({ ...first, speed: 2 }, 0), playbackBindingKey({ ...first, speed: 2, clipId: 'piece' }, 0), 'other speeds preserve placement boundaries')
const key = playbackVideoKey(last)
const frame = (video: typeof last | null, media: number, element: number, ready = true, seeking = false) => acceptPlaybackFrame(key, video, media, element, ready, seeking, 1000/24)
assert.equal(frame(last, 0, 0, false), false, 'initial callback cannot run before seek readiness')
assert.equal(frame(last, 0, 60000), false, 'queued pre-seek callback rejected after seek')
assert.equal(frame(last, 60000, 60000, true, true), false, 'in-flight seek rejected')
assert.equal(frame(last, 60000, 60000), true)
assert.equal(frame(first, 60000, 60000), false, 'old callback cannot use new clip mapping')
assert.equal(frame(last, 90000, 60000), false, 'stale callback after backward user seek rejected')
assert.equal(frame(null, 60000, 60000), false)
const adjacent: any = {...project, tracks:[{id:'v1',kind:'video',clips:[clip('a',0,30000),clip('b',30000,60000)]}]}
const a = activeVideo(adjacent, 29999, new Set())!
const b = activeVideo(adjacent, 30000, new Set())!
assert.notEqual(playbackVideoKey(a), playbackVideoKey(b), 'same source cuts rearm epoch')
assert.equal(acceptPlaybackFrame(playbackVideoKey(a), b, 30000, 30000, true, false, 42), false)
const faster = {...b, speed: 2}
assert.equal(acceptPlaybackFrame(playbackVideoKey(faster), faster, 30200, 30000, true, false, 42), true)
// The timeline position is the session clock's wall-clock reading, never a
// decoded frame's time, so a frame decoded just before a cut or delivered out
// of order cannot move it (this replaces the old forwardPlaybackPosition guard).
{
  const session = new PlaybackSessionClock(60000, 1000, 1, 0)
  assert.equal(session.position(990), 60000, 'a clock reading older than the anchor cannot put the timeline behind it')
  assert.equal(session.position(1040), 60040)
  const mon = new MediaProgressMonitor(1000)
  mon.sample(60300, 60300, 1300, false, false)
  mon.sample(60400, 60400, 1400, false, false)
  assert.equal(mon.lastProgressAt, 1400)
  mon.sample(60200, 60400, 1410, false, false)
  assert.equal(mon.lastProgressAt, 1400, 'an out-of-order (older) frame is not progress')
  mon.sample(59960, 60410, 1420, false, false)
  assert.equal(mon.following, 'media', 'a frame just before the cut does not flip the monitor')
  assert.equal(mon.lastProgressAt, 1400, 'a frame before the cut is not progress either')
  assert.equal(session.position(1040), 60040, 'media samples never move the session clock')
}
const tracker = new PlaybackSeekTracker(1000)
tracker.published(1100); tracker.published(1200)
assert.equal(tracker.external(1100), false)
assert.equal(tracker.external(1200), false)
assert.equal(tracker.external(7000), true, 'same-clip user seek starts a new epoch')
tracker.published(7100)
assert.equal(tracker.external(7100), false)
assert.equal(tracker.external(500), true, 'backward external seek detected')
// Publication cadence of the real path (PlaybackSessionClock.shouldPublish, 32 ms).
{
  const gap = new PlaybackSessionClock(2300, 0, 1, 0)
  gap.markPublished(100, 2350)
  const boundary = nextPlaybackBoundaryMs(1, null, 2400)
  assert.equal(boundary, 2400, 'inside a gap the next clip start is the boundary')
  assert.equal(gap.shouldPublish(120, 2399, boundary), false, 'inside a gap the usual cadence is sufficient')
  assert.equal(gap.shouldPublish(120, 2401, boundary), true, 'crossing the next clip start must publish before the next cadence tick')
  assert.equal(gap.shouldPublish(132, 2399, boundary), true, 'ordinary publication keeps its cadence')
  const reverse = new PlaybackSessionClock(2500, 0, -1, 0)
  reverse.markPublished(100, 2450)
  assert.equal(nextPlaybackBoundaryMs(-1, null, 2400), null, 'reverse playback in a gap has no boundary')
  assert.equal(reverse.shouldPublish(120, 2440, nextPlaybackBoundaryMs(-1, null, 2400)), false, 'reverse playback keeps its cadence')
  assert.equal(reverse.shouldPublish(132, 2440, null), true)
  const reverseInClip = new PlaybackSessionClock(2500, 0, -1, 0)
  reverseInClip.markPublished(100, 2410)
  assert.equal(reverseInClip.shouldPublish(120, 2399, nextPlaybackBoundaryMs(-1, { startMs: 2400, durMs: 500 }, null)), true, 'reverse playback publishes when it crosses the start of the clip')
}

// Boundary update and a same-clip user seek can be batched before React renders
// the next clip; the handoff must release even when the element has ended.
const handoffTracker = new PlaybackSeekTracker(29500)
const handoff = new PlaybackHandoff(handoffTracker)
assert.equal(handoff.begin(), true)
handoffTracker.published(30000)
assert.equal(handoff.observe(29500), 'wait')
assert.equal(handoff.observe(28000), 'seek')
assert.equal(handoff.observe(28000), 'continue')
assert.equal(handoff.begin(), true, 'a later boundary can hand off again')
assert.equal(handoff.begin(), false, 'duplicate ended/frame cannot hand off twice')

const explicitTracker = new PlaybackSeekTracker(29500, 4)
const explicitHandoff = new PlaybackHandoff(explicitTracker)
explicitHandoff.begin()
explicitTracker.published(30000)
assert.equal(explicitHandoff.observe(29500, 5), 'seek', 'same-position user seek cancels handoff')
explicitTracker.published(29600)
assert.equal(explicitHandoff.observe(29600, 6), 'seek', 'seek matching an unacknowledged clock update is still explicit')

// The tracker must use the same representation as App, even if a caller
// publishes a raw fractional media clock value instead of its usual clamp.
const fractional = new PlaybackSeekTracker(900)
for (const value of [1000.4, 1001.6, 1002.2, 1003.9]) {
  const sent = fractional.published(value)
  assert.equal(sent, normalizePlayheadMs(value))
  assert.equal(fractional.external(normalizePlayheadMs(sent)), false)
}
const boundaryTracker = new PlaybackSeekTracker(100)
const boundaryHandoff = new PlaybackHandoff(boundaryTracker)
boundaryHandoff.begin()
const boundary = boundaryTracker.published(200.49)
assert.equal(boundaryHandoff.observe(normalizePlayheadMs(boundary)), 'wait')
assert.equal(boundaryHandoff.observe(0, 1), 'seek')
assert.equal(boundaryTracker.published(-2.8), 0)
assert.equal(boundaryTracker.external(0, 1), false)
assert.equal(canStartPreviewMedia(0), false, 'pre-metadata seek must wait for canplay')
assert.equal(canStartPreviewMedia(1), false)
assert.equal(canStartPreviewMedia(2), true, 'canplay can retry deferred startup')

const productionTracker = new PlaybackSeekTracker(900)
for (const mediaTime of [1000.4, 1001.6, 1002.2, 1003.9, -4, 10000.4]) {
  const bounded = previewPlaybackClockPosition(mediaTime, 9000, null).positionMs
  const published = productionTracker.published(bounded)
  assert.equal(productionTracker.external(normalizePlayheadMs(published)), false)
}
assert.equal(previewPlaybackClockPosition(-4.2, 9000, null).positionMs, 0)
assert.equal(previewPlaybackClockPosition(9001.2, 9000, null).positionMs, 9000)

// ui.playhead can be accepted against an older observable snapshot while a
// playback publication of the same value is still pending. The command's
// explicit revision must make that value a seek, not a clock acknowledgment.
const debugTracker = new PlaybackSeekTracker(29000, 7)
const debugHandoff = new PlaybackHandoff(debugTracker)
debugHandoff.begin()
debugTracker.published(29500)
assert.equal(debugHandoff.observe(29500, 8), 'seek', 'debug seek matching pending clock value cancels handoff')

// PlaybackSessionClock stays continuous across cuts/gaps, skips duplicate ms ticks,
// crosses cut boundaries immediately, and re-anchors cleanly on explicit seeks.
{
  const session = new PlaybackSessionClock(0, 1000, 1, 0)
  assert.equal(session.position(1016), 16)
  assert.equal(session.shouldPublish(1000, 0.2, 200, 33), true)
  session.markPublished(1000, 0.2)
  assert.equal(session.shouldPublish(1040, 0.4, 200, 33), false, 'duplicate normalized ms tick is suppressed without updating dispatch')
  assert.equal(session.shouldPublish(1016, 200, 200, 33), true, 'boundary crossing publishes ahead of cadence')
  session.markPublished(1016, 200)
  assert.equal(session.syncExternal(200, 0, 1200, 1), 200, 'unrelated render keeps elapsed wall clock')
  assert.equal(session.syncExternal(500, 1, 1200, 1), 500, 'new seekRevision re-anchors session clock immediately')
  assert.equal(session.position(1250), 550)
  assert.equal(nextPlaybackBoundaryMs(1, { startMs: 200, durMs: 200 }, 600), 400)
  assert.equal(nextPlaybackBoundaryMs(1, null, 2400), 2400)
  assert.equal(nextPlaybackBoundaryMs(-1, { startMs: 200, durMs: 200 }, 2400), 200)
}

// MediaProgressMonitor tolerates normal cut spin-up without stalling the clock,
// and requests resync when a decoder stops advancing or jumps far ahead.
{
  const mon = new MediaProgressMonitor(1000)
  assert.equal(mon.resyncDue(1045), false)
  mon.sample(100, 145, 1045, false, false)
  mon.sample(116, 161, 1061, false, false)
  assert.equal(mon.following, 'media')
  assert.equal(mon.resyncDue(1700), true, '600 ms with no media progress triggers resync')
  assert.equal(mon.following, 'timeline')
}

// When canplay arrives late the running timeline has already moved beyond
// the parked frame. A second seek during slow preroll cancels the first one.
for (const scenario of ['slow', 'wedged', 'explicit', 'error', 'proxy', '4k', 'parked', 'no-still', 'seeking']) {
  const sim = new Sim()
  const video = Object.assign(new FakeVideo(sim, {
    loadMs: 288, parkedAtS: scenario === 'parked' ? 0 : undefined,
    seekMs: (_, reloads) => scenario === 'wedged' && !reloads ? null : 1856,
    frameCallbacks: true,
    decodeRate: scenario === 'parked' ? 0 : 1,
  }), scenario === '4k' ? { videoWidth: 4096, videoHeight: 2160 } : { videoWidth: 7680, videoHeight: 4320 })
  const state: { current: FreeRunState } = { current: {
    rate: 1, playheadMs: 0, durationMs: 30000, frameMs: 1000 / 60, seekRevision: 0,
    video: { ...first, kind: scenario === 'proxy' ? 'proxy' : 'source' }, voiceoverPlayback: null,
  } }
  // Loaded sample from an earlier stopped position must still be seeked.
  if (scenario !== 'seeking') video.addEventListener('loadeddata', () => video.parkAt(8.5))
  video.seeking = scenario === 'seeking'
  const start = sim.now
  const landings: number[] = []
  video.addEventListener('seeked', () => landings.push(sim.now - start))
  const frames = new Set<number>()
  const still = { capture() {}, clear() {}, presented() { frames.add(video.currentTime) } }
  const cleanup = runFreeRunClock({
    video, callbacks: sim.callbacks, expectedKey: playbackVideoKey(state.current.video), state,
    still: { current: scenario === 'no-still' ? null : still },
    sessionClock: new PlaybackSessionClock(0, sim.now), tracker: new PlaybackSeekTracker(0),
    scheduler: sim.scheduler, publish: () => {}, stop: () => {},
  })
  const advance = (ms: number) => {
    for (let t = 0; t < ms; t += 16) sim.runFrame(video, 16)
  }
  advance(960)
  if (scenario === 'parked') {
    assert.ok(video.seeks.length === 1 && video.seeks[0] > 0.5, 'no initial write means ordinary drift correction')
  } else if (['proxy', '4k', 'no-still', 'seeking'].includes(scenario)) {
    assert.deepEqual(video.seeks, [0.288, 0.896], scenario)
  } else {
    assert.deepEqual(video.seeks, [0.288], 'let the opening seek finish')
    if (scenario === 'explicit') {
      state.current.playheadMs = 8000
      state.current.seekRevision++
      advance(16)
      assert.equal(video.seeks[1], 8, 'user seek supersedes slow startup immediately')
    } else if (scenario === 'error') {
      video.error = { code: 3 } as MediaError
      advance(16)
      assert.equal(video.reloads, 1, 'decoder errors still reload immediately')
    } else {
      const wedged = scenario === 'wedged'
      sim.presentFrame(0)
      assert.equal(frames.size, 0, 'a stale callback cannot release the still')
      if (!wedged) {
        sim.presentFrame(video.currentTime)
        assert.equal(frames.size, 0, 'a target callback must wait for landing')
      }
      advance(wedged ? 6848 : 1520)
      assert.equal(video.reloads, wedged ? 1 : 0, 'reload only if the opening seek never lands')
      assert.equal(video.seeks.length, wedged ? 2 : 1, 'protect the first seek after reload too')
      assert.deepEqual(landings, [wedged ? 7440 : 2144])
      assert.ok(frames.size > 10, 'distinct pictures advance after landing')
      advance(1712)
      assert.ok(video.seeks.at(-1)! > (wedged ? 7 : 2), 'correct persistent drift once playback resumes')
    }
  }
  cleanup()
}

// A cold decoder reaches the requested opening while the session clock has
// already moved on. A seek here can discard the only playable frames.
for (const scenario of ['cold', 'short', 'frozen', 'seek', 'error', 'fallback', 'too-late', 'trim', 'proxy', '4k', 'no-still', 'pending']) {
  const sim = new Sim()
  const loadMs = scenario === 'short' ? 288 : scenario === 'too-late' ? 2208 : 1248
  const video = Object.assign(new FakeVideo(sim, {
    loadMs, seekMs: () => scenario === 'frozen' ? null : 2800,
    decodeRate: scenario === 'frozen' ? 0 : 0.5, frameCallbacks: true,
  }), { videoWidth: scenario === '4k' ? 4096 : 7680, videoHeight: scenario === '4k' ? 2160 : 4320 })
  video.seeking = scenario === 'pending'
  const state: { current: FreeRunState } = { current: {
    rate: 1, playheadMs: 0, durationMs: 30000, frameMs: 1000 / 60, seekRevision: 0,
    video: { ...first, kind: scenario === 'proxy' ? 'proxy' : 'source', srcInMs: scenario === 'trim' ? 1000 : 0 },
    voiceoverPlayback: null,
  } }
  const clock = new PlaybackSessionClock(0, sim.now)
  const frames = new Set<number>()
  const still = { capture() {}, clear() {}, presented() { if (!video.seeking) frames.add(video.currentTime) } }
  const cleanup = runFreeRunClock({
    video, callbacks: sim.callbacks, expectedKey: playbackVideoKey(state.current.video), state,
    still: { current: scenario === 'no-still' ? null : still },
    sessionClock: clock, tracker: new PlaybackSeekTracker(0),
    scheduler: sim.scheduler, publish() {}, stop() {},
  })
  const advance = (ms: number) => {
    for (let t = 0; t < ms; t += 16) {
      sim.runFrame(video, 16)
      state.current.playheadMs = clock.position(sim.now)
    }
  }
  advance(loadMs)
  if (['too-late', 'trim', 'proxy', '4k', 'no-still', 'pending'].includes(scenario)) {
    assert.equal(video.seeks[0], loadMs / 1000 + (scenario === 'trim' ? 1 : 0), scenario)
  } else {
    assert.equal(video.paused, false)
    advance(544)
    assert.deepEqual(video.seeks, [], 'start from the requested opening without a drift seek')
    assert.equal(state.current.playheadMs, loadMs + 544)
    if (scenario === 'seek') {
      state.current.playheadMs = 8000
      state.current.seekRevision++
      advance(16)
      assert.deepEqual(video.seeks, [8])
    } else if (scenario === 'error') {
      video.error = { code: 3 } as MediaError
      advance(16)
      assert.equal(video.reloads, 1)
    } else if (scenario === 'frozen') {
      advance(5856)
      assert.equal(video.reloads, 1, 'a stuck opening and subsequent stuck seek still reload')
      advance(loadMs)
      assert.ok(video.seeks[1] > 7, 'a reload must chase the live position')
    } else {
      assert.ok(frames.size > 25)
      for (let t = 0; t < 2000 && !video.seeking; t += 16) advance(16)
      assert.equal(video.seeks.length, 1, 'correct growing lag after a bounded opening')
      const correction = video.seeks[0]
      if (scenario === 'fallback') {
        video.b.frameCallbacks = false
        advance(2800)
        sim.presentFrame(correction)
        advance(1008)
        assert.equal(video.seeks.length, 2, 'a target callback plus advancing currentTime cannot earn more time')
        cleanup()
        continue
      }
      advance(2800 + 1008)
      assert.equal(video.seeks.length, 1, 'a late correction gets time to present moving pictures')
      assert.ok(video.currentTime > correction + 0.45 && !video.seeking)
      advance(1056)
      assert.equal(video.seeks.length, 2, 'still correct persistent lag after two seconds')
      console.log('PASS', scenario, { loadMs, seeks: video.seeks, uniqueFrames: frames.size })
    }
  }
  cleanup()
}

// Monitor audio avoids redundant seeks within 20 ms (0 -> 0 startup seek).
assert.equal(shouldSeekMonitorAudio(0, 0), false)
assert.equal(shouldSeekMonitorAudio(0.015, 0), false)
assert.equal(shouldSeekMonitorAudio(0.3, 0), true)

// Forward play starting at 0 (even when rAF timestamp precedes performance.now)
// and reverse play starting at durationMs must not stop on frame 0.
assert.deepEqual(previewPlaybackClockPosition(0, 12000, null, 1), { positionMs: 0, stop: false })
assert.deepEqual(previewPlaybackClockPosition(12000, 12000, null, -1), { positionMs: 12000, stop: false })
assert.deepEqual(previewPlaybackClockPosition(12000, 12000, null, 1), { positionMs: 12000, stop: true })
assert.deepEqual(previewPlaybackClockPosition(0, 12000, null, -1), { positionMs: 0, stop: true })
assert.deepEqual(previewPlaybackClockPosition(0, 0, null, 1), { positionMs: 0, stop: true })
console.log('PASS preview playback clock guards and delayed original startup')
