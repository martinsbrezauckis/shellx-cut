import { activeVideo } from '../../src/panels/Preview/model'
import { runFreeRunClock, type FreeRunState, type FreeRunVideo } from '../../src/panels/Preview/freeRunClock'
import { PlaybackSeekTracker, PlaybackSessionClock, playbackVideoKey } from '../../src/panels/Preview/playbackClock'

export interface Behaviour {
  /** Delay from mount until metadata, data and canplay arrive together. */
  loadMs?: number
  /** Seek latency; null makes that seek never complete. `reloads` counts load() calls. */
  seekMs?: (seekIndex: number, reloads: number) => number | null
  /** Dispatch seeked after the decoder has resumed for this long. */
  seekedDelayMs?: number
  /** Time from completing a seek to advancing the first frame. */
  resumeDelayMs?: number
  /** Fraction of playback speed sustainable under load. */
  decodeRate?: number
  /** Frame callbacks with mediaTime (WKWebView/WebView2); none on WebKitGTK here. */
  frameCallbacks?: boolean
  /** Report a frame from the element's initial position before the start seek. */
  staleInitialFrame?: boolean
  /** Media time (s) at which the element stops advancing without any event. */
  freezeAtS?: number
  /** Like freezeAtS, but the element stays frozen through seeks until it is reloaded. */
  freezeUntilReloadAtS?: number
  /** Media time (s) at which the element fails with this MediaError code. */
  errorAt?: { s: number; code: number }
  /** Media time (s) at which the element's position jumps forward unasked. */
  jumpAt?: { s: number; toS: number }
  /** Already loaded and paused at this media time when the clock starts (the base deck parked it). */
  parkedAtS?: number
  /** Already loaded and PLAYING at this media time (a cut inside one recording). */
  playingAtS?: number
  /** Delay between play() and the first advancing media frame. */
  playDelayMs?: number
}

export class FakeVideo implements FreeRunVideo {
  readyState = 0
  seeking = false
  paused = true
  ended = false
  playbackRate = 1
  error: MediaError | null = null
  seeks: number[] = []
  reloads = 0
  private time = 0
  private listeners = new Map<string, Set<() => void>>()
  private pendingSeek: { doneAt: number } | null = null
  private seekedAt = Infinity
  private loadAt: number
  private playingAt = 0
  private frozen = false
  constructor(private readonly sim: Sim, readonly b: Behaviour) {
    this.loadAt = sim.now + (b.loadMs ?? 160)
    if (b.parkedAtS !== undefined) { this.readyState = 4; this.time = b.parkedAtS }
    if (b.playingAtS !== undefined) { this.readyState = 4; this.time = b.playingAtS; this.paused = false }
  }
  get currentTime() { return this.time }
  set currentTime(s: number) {
    this.time = s
    this.ended = false
    this.seeking = true
    this.seekedAt = Infinity
    const latency = (this.b.seekMs ?? (() => 12))(this.seeks.length, this.reloads)
    this.seeks.push(s)
    this.pendingSeek = latency === null ? null : { doneAt: this.sim.now + latency }
    if (this.b.freezeUntilReloadAtS === undefined || this.reloads > 0) this.frozen = false
    this.emit('seeking')
  }
  parkAt(s: number) { this.paused = true; this.seeking = false; this.pendingSeek = null; this.readyState = 4; this.time = s }
  play() {
    if (this.paused) {
      this.playingAt = this.sim.now + (this.b.playDelayMs ?? 0)
      this.paused = false
      this.emit('play')
    }
    return Promise.resolve()
  }
  pause() { this.paused = true }
  load() {
    this.reloads += 1
    this.seekedAt = Infinity
    this.frozen = false
    this.error = null
    this.readyState = 0
    this.time = 0
    this.seeking = false
    this.pendingSeek = null
    this.loadAt = this.sim.now + (this.b.loadMs ?? 160)
  }
  addEventListener(type: string, cb: () => void) {
    if (!this.listeners.has(type)) this.listeners.set(type, new Set())
    this.listeners.get(type)!.add(cb)
  }
  removeEventListener(type: string, cb: () => void) { this.listeners.get(type)?.delete(cb) }
  emit(type: string) { for (const cb of [...(this.listeners.get(type) ?? [])]) cb() }
  /** Advance the element by one display frame; returns true when a new frame was presented. */
  step(dt: number): boolean {
    if (this.readyState === 0 && !this.error && this.sim.now >= this.loadAt) {
      this.readyState = 4
      if (this.b.staleInitialFrame) this.sim.presentFrame(this.time)
      for (const type of ['loadedmetadata', 'loadeddata', 'canplay', 'canplaythrough']) this.emit(type)
      return false
    }
    if (this.pendingSeek && this.sim.now >= this.pendingSeek.doneAt) {
      this.pendingSeek = null
      this.seeking = false
      this.playingAt = Math.max(this.playingAt, this.sim.now + (this.b.resumeDelayMs ?? 0))
      this.seekedAt = this.sim.now + (this.b.seekedDelayMs ?? 0)
    }
    if (this.sim.now >= this.seekedAt) {
      this.seekedAt = Infinity
      this.emit('seeked')
    }
    if (this.error || this.paused || this.seeking || this.readyState < 2 || this.frozen || this.sim.now < this.playingAt) return false
    this.time += (dt / 1000) * this.playbackRate * (this.b.decodeRate ?? 1)
    const { freezeAtS, freezeUntilReloadAtS, errorAt, jumpAt } = this.b
    if (freezeAtS !== undefined && this.time >= freezeAtS && this.seeks.length <= 1) { this.time = freezeAtS; this.frozen = true }
    if (freezeUntilReloadAtS !== undefined && this.time >= freezeUntilReloadAtS && this.reloads === 0) { this.time = freezeUntilReloadAtS; this.frozen = true }
    if (errorAt && this.time >= errorAt.s && this.seeks.length <= 1) {
      this.error = { code: errorAt.code } as MediaError
      this.time = 0
      this.emit('error')
      return false
    }
    if (jumpAt && this.time >= jumpAt.s && this.time < jumpAt.toS && this.seeks.length <= 1) this.time = jumpAt.toS
    if (this.time >= 90) { this.time = 90; this.ended = true; this.paused = true; this.emit('ended') }
    return true
  }
}

export class Sim {
  now = 1000
  private frameCbs = new Map<number, (now: number) => void>()
  private videoCbs = new Map<number, (now: number, meta: { mediaTime: number }) => void>()
  private nextId = 1
  scheduler = {
    now: () => this.now,
    requestFrame: (cb: (now: number) => void) => { const id = this.nextId++; this.frameCbs.set(id, cb); return id },
    cancelFrame: (id: number) => { this.frameCbs.delete(id) },
  }
  callbacks = {
    request: (cb: (now: number, meta: { mediaTime: number }) => void) => { const id = this.nextId++; this.videoCbs.set(id, cb); return id },
    cancel: (id: number) => { this.videoCbs.delete(id) },
  }
  presentFrame(mediaTime: number) {
    const cbs = [...this.videoCbs.values()]
    this.videoCbs.clear()
    for (const cb of cbs) cb(this.now, { mediaTime })
  }
  runFrame(video: FakeVideo, dt: number) {
    this.now += dt
    const presented = video.step(dt)
    if (presented && video.b.frameCallbacks) this.presentFrame(video.currentTime)
    const cbs = [...this.frameCbs.values()]
    this.frameCbs.clear()
    for (const cb of cbs) cb(this.now)
  }
}

export const clip = (id: string, a: number, b: number) => ({ id, asset: 'a', src_in_ms: a, src_out_ms: b })
export const project: any = { assets: { a: { proxy: '/a.mp4' } }, tracks: [
  { id: 'v1', kind: 'video', clips: [clip('first', 0, 30000), { kind: 'gap', duration_ms: 30000 }, clip('last', 60000, 90000)] },
  { id: 'v2', kind: 'video', clips: [{ kind: 'gap', duration_ms: 30000 }, clip('middle', 30000, 60000)] },
] }

export interface Outcome { samples: number[]; video: FakeVideo; stopped: boolean; plateauMs: number; backMs: number; forwardMs: number }

export function play(b: Behaviour, startMs = 60030, durationMs = 4000, userSeek?: { atMs: number; toMs: number }): Outcome {
  const sim = new Sim()
  const video = new FakeVideo(sim, b)
  let seekRevision = 0
  const state: { current: FreeRunState } = { current: {
    rate: 1, playheadMs: startMs, durationMs: 90000, frameMs: 1000 / 24, seekRevision, video: activeVideo(project, startMs, new Set()), voiceoverPlayback: null,
  } }
  const tracker = new PlaybackSeekTracker(startMs, seekRevision)
  const expectedKey = playbackVideoKey(state.current.video)
  let stopped = false
  const render = (playheadMs: number) => {
    state.current = { ...state.current, playheadMs, seekRevision, video: activeVideo(project, playheadMs, new Set()) }
  }
  const cleanup = runFreeRunClock({
    video, callbacks: sim.callbacks, expectedKey, state, tracker, scheduler: sim.scheduler,
    publish: (positionMs) => render(tracker.published(positionMs)),
    stop: () => { stopped = true },
  })
  const samples: number[] = []
  for (let elapsed = 0; elapsed < durationMs && !stopped; elapsed += 16) {
    if (userSeek && elapsed >= userSeek.atMs && elapsed < userSeek.atMs + 16) { seekRevision += 1; render(userSeek.toMs) }
    sim.runFrame(video, 16)
    samples.push(state.current.playheadMs)
    if (playbackVideoKey(state.current.video) !== expectedKey) break
  }
  cleanup()
  let plateauMs = 0
  let run = 0
  let backMs = 0
  let forwardMs = 0
  for (let i = 1; i < samples.length; i += 1) {
    const d = samples[i] - samples[i - 1]
    run = d === 0 ? run + 16 : 0
    plateauMs = Math.max(plateauMs, run)
    if (-d > backMs && !(userSeek && Math.abs(samples[i] - userSeek.toMs) < 100)) backMs = -d
    if (d > forwardMs && !(userSeek && Math.abs(samples[i] - userSeek.toMs) < 100)) forwardMs = d
  }
  return { samples, video, stopped, plateauMs, backMs, forwardMs }
}

export function slowRecovery(latency: number, delay: number, speed: number, resumeDelayMs?: number, original?: boolean) {
  const sim = new Sim()
  const video = new FakeVideo(sim, { parkedAtS: 8, freezeAtS: 8, seekMs: () => latency, seekedDelayMs: delay, decodeRate: speed, resumeDelayMs })
  let completed = 0
  let movingFrames = 0
  video.addEventListener('seeked', () => { completed++ })
  const placement = { ...activeVideo(project, 0, new Set())!, srcInMs: 8000, srcOutMs: 38000, srcMs: 8000 }
  const state: { current: FreeRunState } = { current: {
    rate: 1, playheadMs: 0, durationMs: 30000, frameMs: 1000 / 60, seekRevision: 0, video: placement, voiceoverPlayback: null,
  } }
  if (original) placement.kind = 'source'
  const sessionClock = new PlaybackSessionClock(0, sim.now)
  const cleanup = runFreeRunClock({
    video, callbacks: sim.callbacks, expectedKey: playbackVideoKey(placement), state,
    sessionClock, tracker: new PlaybackSeekTracker(0), scheduler: sim.scheduler, publish: () => {}, stop: () => {},
  })
  for (let elapsed = 0; elapsed < 10000; elapsed += 16) {
    if (video.seeking) video.b.freezeAtS = undefined
    // Count decoded movement, excluding currentTime writes and clock ticks.
    const before = video.currentTime
    sim.runFrame(video, 16)
    if (!video.seeking && video.currentTime > before) movingFrames++
    state.current.playheadMs = sessionClock.position(sim.now)
  }
  cleanup()
  return { video, state, completed, movingFrames, placement }
}

export function slowOriginal(width = 7680, kind: 'source' | 'proxy' = 'source') {
  const sim = new Sim()
  const video = Object.assign(new FakeVideo(sim, { parkedAtS: 0, decodeRate: 0, seekMs: () => 2800 }),
    { videoWidth: width, videoHeight: width * 9 / 16 })
  const state: { current: FreeRunState } = { current: {
    rate: 1, playheadMs: 0, durationMs: 30000, frameMs: 1000 / 60, seekRevision: 0,
    video: { ...activeVideo(project, 0, new Set())!, kind }, voiceoverPlayback: null,
  } }
  const sessionClock = new PlaybackSessionClock(0, sim.now)
  const cleanup = runFreeRunClock({
    video, callbacks: sim.callbacks, expectedKey: playbackVideoKey(state.current.video), state,
    sessionClock, tracker: new PlaybackSeekTracker(0), scheduler: sim.scheduler, publish: () => {}, stop: () => {},
  })
  sim.presentFrame(0)
  return { sim, video, cleanup }
}
