import { sourceMsAtTimelinePosition, timelineMsAtSourcePosition } from '../../lib/mediaTime'
import type { ActiveVideo } from './model'
import { continuesInPlace } from './baseDeckPlan'
import {
  acceptPlaybackFrame,
  canStartPreviewMedia,
  MEDIA_REJOIN_MS,
  MEDIA_RESYNC_INTERVAL_MS,
  MEDIA_STALL_MS,
  MEDIA_START_IN_PLACE_MS,
  MediaProgressMonitor,
  nextPlaybackBoundaryMs,
  PlaybackHandoff,
  PlaybackRecovery,
  PlaybackSessionClock,
  mediaTimingCapability,
  playbackVideoKey,
  playbackBindingKey,
  startsInPlace,
  type PlaybackSeekTracker,
} from './playbackClock'
import { previewPlaybackClockPosition } from './useVoiceoverPlayback'

type VideoFrameCallback = (now: number, meta: { mediaTime: number }) => void

/** The parts of HTMLVideoElement the free-run clock reads and drives. */
export type FreeRunVideo = Pick<HTMLVideoElement,
  'readyState' | 'currentTime' | 'seeking' | 'paused' | 'ended' | 'playbackRate' | 'error'
  | 'play' | 'pause' | 'load' | 'addEventListener' | 'removeEventListener'>
  & Partial<Pick<HTMLVideoElement, 'videoWidth' | 'videoHeight'>>

export interface FreeRunFrameCallbacks {
  request: (cb: VideoFrameCallback) => number
  cancel: (handle: number) => void
}

/** Animation-frame clock; injectable so the clock can be driven deterministically. */
export interface FreeRunScheduler {
  now: () => number
  requestFrame: (cb: (now: number) => void) => number
  cancelFrame: (handle: number) => void
}

export interface FreeRunState {
  rate: number
  playheadMs: number
  durationMs: number
  frameMs: number
  seekRevision: number
  video: ActiveVideo | null
  /** End of the uninterrupted source run, before a gap or different mapping. */
  continuousEndMs?: number
  nextVideoStartMs?: number | null
  voiceoverPlayback: { outMs: number | null } | null
}

export interface FreeRunArgs {
  video: FreeRunVideo
  callbacks: FreeRunFrameCallbacks
  /** Initial placement; contiguous pieces retain this clock instance. */
  expectedKey: string | null
  /** Latest rendered state, read on every callback. */
  state: { readonly current: FreeRunState }
  tracker: PlaybackSeekTracker
  /** Publish a playback clock position (not a user seek). */
  publish: (positionMs: number) => void
  /** Stop playback at the end of program content. */
  stop: () => void
  /** The deck still shows this element after the next render. */
  isCurrentVideo?: () => boolean
  still?: { readonly current: { capture: () => void; clear: () => void; presented: () => void } | null }
  scheduler?: FreeRunScheduler
  /** Shared continuous session clock across cuts and gaps when owned by Preview. */
  sessionClock?: PlaybackSessionClock
}

const browserScheduler: FreeRunScheduler = {
  now: () => performance.now(),
  requestFrame: (cb) => requestAnimationFrame(cb),
  cancelFrame: (handle) => cancelAnimationFrame(handle),
}

/** Forward 1x playback keeps the wall clock running through decoder
 * recovery. Contiguous cuts retain the same playing element. */
export function runFreeRunClock(args: FreeRunArgs): () => void {
  const { video: v, callbacks, state: cfg, tracker, publish, stop } = args
  let expectedKey = args.expectedKey
  let clockVideo = cfg.current.video
  const scheduler = args.scheduler ?? browserScheduler
  const initialSeekRevision = cfg.current.seekRevision
  const ownsPublish = !args.sessionClock
  const clock = args.sessionClock ?? new PlaybackSessionClock(cfg.current.playheadMs, scheduler.now(), cfg.current.rate, initialSeekRevision)
  const monitor = new MediaProgressMonitor(scheduler.now())
  let lastSeekRevision = initialSeekRevision
  let rafId = 0
  let fallbackRaf = 0
  let stopped = false
  const handoff = new PlaybackHandoff(tracker)
  let lastFrameAt = scheduler.now()
  let presentedAt = -Infinity
  let presentedMs = -Infinity
  const largeOriginal = () => cfg.current.video?.kind === 'source'
    && (v.videoWidth ?? 0) * (v.videoHeight ?? 0) > 4096 * 2160
  let openingMs = canStartPreviewMedia(v.readyState) ? null : cfg.current.playheadMs
  let openingUntil = -Infinity
  let ready = false
  let initialised = false
  let seekTargetMs = 0
  let earlyFrameMs = -Infinity
  let seekOrigin = { key: expectedKey, revision: initialSeekRevision }
  let recovery: PlaybackRecovery | null = null
  // Only explicit seeks and forced recoveries must wake a nearby element.
  const seekMedia = (positionMs: number, now: number, force = false, userSeek = false) => {
    const c = cfg.current
    if (!c.video) return
    earlyFrameMs = presentedAt = presentedMs = -Infinity
    seekOrigin = { key: expectedKey, revision: c.seekRevision }
    const end = Math.max(c.video.startMs + c.video.durMs, c.continuousEndMs ?? 0)
    const sourceOutMs = c.video.srcInMs + (end - c.video.startMs) * c.video.speed
    seekTargetMs = sourceMsAtTimelinePosition({ ...c.video, srcOutMs: sourceOutMs }, positionMs)
    ready = false
    const fromMs = v.currentTime * 1000
    const behindMs = seekTargetMs - fromMs
    const clipStartInPlace = v.paused && !v.seeking
      && canStartPreviewMedia(v.readyState)
      && Math.abs(seekTargetMs - c.video.srcInMs) <= c.frameMs * 2
      && behindMs >= -Math.max(120, c.frameMs * 3)
      && behindMs <= 250 * Math.max(1, c.video.speed)
    // Keep nearby standby positions even when the park seek is still in flight.
    const nearby = clipStartInPlace || startsInPlace(v.paused, false, v.readyState, behindMs, c.video.speed)
    if (!force && !userSeek && nearby) seekTargetMs = fromMs
    else if (force || Math.abs(behindMs) > c.frameMs / 2) {
      const still = !userSeek && largeOriginal() ? args.still?.current : null
      const wasSeeking = v.seeking
      still?.capture()
      v.currentTime = seekTargetMs / 1000
      // On Linux a slow opening or reload seek can outlast the stall timer.
      // Give a fresh automatic seek the same bounded window as a correction.
      if (force || (still && !wasSeeking && v.seeking)) {
        recovery = new PlaybackRecovery(monitor.lastProgressAt, now, fromMs, wasSeeking)
      }
    }
    ready = !v.seeking && Math.abs(v.currentTime * 1000 - seekTargetMs) <= c.frameMs
    if (ready && recovery) recovery.landedAt = now
    v.playbackRate = c.video.speed
    if (v.paused) void v.play().catch(() => {})
  }
  // `explicit`: a user seek moved the playhead, so the timeline restarts there.
  const startPlay = (explicit: boolean) => {
    const c = cfg.current
    if (!c.video || playbackVideoKey(c.video) !== expectedKey) return
    const now = scheduler.now()
    if (explicit && ownsPublish) clock.reanchor(c.playheadMs, now, c.rate, c.seekRevision)
    let targetMs = clock.syncExternal(c.playheadMs, c.seekRevision, now, c.rate)
    recovery = null
    openingUntil = -Infinity
    initialised = canStartPreviewMedia(v.readyState)
    if (!initialised) { ready = false; return }
    // A cold Linux decoder may have just reached the requested frame. Give
    // it one bounded run before correcting drift caused by the load itself.
    if (!explicit && openingMs !== null && c.seekRevision === initialSeekRevision && expectedKey === args.expectedKey
      && largeOriginal() && args.still?.current && v.paused && !v.seeking && !v.ended && !v.error
      && Math.abs(sourceMsAtTimelinePosition(c.video, openingMs) - v.currentTime * 1000) <= c.frameMs / 2) {
      const delay = targetMs - openingMs
      if (delay > MEDIA_START_IN_PLACE_MS && delay <= 2 * MEDIA_RESYNC_INTERVAL_MS) {
        targetMs = openingMs
        openingUntil = now + Math.max(MEDIA_STALL_MS, delay)
      }
    }
    openingMs = null
    monitor.restart(now)
    seekMedia(targetMs, now, false, explicit)
  }
  // Start the playback recovery window at landing, however slow the seek.
  const recovering = (now: number) => {
    if (v.error) return false
    if (!recovery) return now < openingUntil && !v.paused && !v.seeking && !v.ended
    return recovery.pending(now, monitor.lastProgressAt,
      () => !!args.still?.current && presentedMs > seekTargetMs + cfg.current.frameMs && advancingOriginal(now, true))
  }
  // Above 4K WebKit reports time in bursts. Require both progress and a distinct picture.
  const advancingOriginal = (now: number, lateSeek = false) => {
    const c = cfg.current
    if (!c.video || !largeOriginal() || !ready || v.error || v.seeking || v.paused || v.ended
      || now - monitor.lastProgressAt > MEDIA_STALL_MS || now - presentedAt > 2 * MEDIA_RESYNC_INTERVAL_MS) return false
    const mediaMs = v.currentTime * 1000
    const lag = clock.position(now) - timelineMsAtSourcePosition(c.video, mediaMs)
    return mediaMs - seekTargetMs > MEDIA_REJOIN_MS * c.video.speed && lag >= 0 && (lateSeek || lag <= MEDIA_RESYNC_INTERVAL_MS)
  }
  const resync = () => {
    const now = scheduler.now()
    // A presented recovery target proves seeking works. Keep it through the next seek.
    const landedPicture = recovery?.presentedTarget && ready && !v.seeking && !v.paused && !v.ended
    const stalled = recovery?.progressAt === monitor.lastProgressAt && !landedPicture
    if (v.error || (initialised && stalled)) {
      recovery = null
      openingMs = null
      initialised = false
      ready = false
      if (v.error) args.still?.current?.clear()
      else if (largeOriginal()) args.still?.current?.capture()
      v.load()
      return
    }
    if (!initialised) return
    monitor.awaitMedia()
    seekMedia(clock.syncExternal(cfg.current.playheadMs, cfg.current.seekRevision, now, cfg.current.rate), now, true)
  }
  const onSeeked = () => {
    if (stopped || !initialised || ready || v.seeking) return
    const c = cfg.current
    if (recovery) recovery.landedAt ??= scheduler.now()
    const mediaMs = v.currentTime * 1000
    const tolerance = c.frameMs * 2
    if (Math.abs(mediaMs - seekTargetMs) <= tolerance) {
      ready = true
      if (Math.abs(earlyFrameMs - mediaMs) <= tolerance && canStartPreviewMedia(v.readyState) && !v.error
        && c.rate === 1 && c.seekRevision === seekOrigin.revision && seekOrigin.key === playbackVideoKey(c.video)
        && (args.isCurrentVideo?.() ?? true)) args.still?.current?.presented()
      return
    }
    // A late seeked may follow resumed playback. Let the monitor measure that progress.
    if (c.rate !== 1 || v.paused || v.ended || v.error || !canStartPreviewMedia(v.readyState)
      || !c.video || c.seekRevision !== seekOrigin.revision || playbackVideoKey(c.video) !== seekOrigin.key
      || !(args.isCurrentVideo?.() ?? true)) return
    const liveMs = sourceMsAtTimelinePosition(c.video, clock.position(scheduler.now()))
    if (mediaMs > seekTargetMs && mediaMs <= liveMs + tolerance && (recovery || mediaMs >= liveMs - tolerance)) ready = true
  }
  // Standalone runner only: publish boundary transitions and cadence ticks.
  const emitTick = (now: number, timelineMs: number) => {
    const c = cfg.current
    const vid = c.video
    if (!vid) return
    const position = previewPlaybackClockPosition(timelineMs, c.durationMs, c.voiceoverPlayback, c.rate)
    if (position.stop) {
      clock.markPublished(now, position.positionMs)
      publish(position.positionMs)
      if (!c.voiceoverPlayback) stop()
      return
    }
    const boundary = nextPlaybackBoundaryMs(c.rate, vid, c.nextVideoStartMs ?? null)
    if (!clock.shouldPublish(now, position.positionMs, boundary)) return
    if (boundary !== null && position.positionMs >= boundary && !handoff.begin()) return
    clock.markPublished(now, position.positionMs)
    publish(position.positionMs)
  }
  // 'continue' when this clock may run: no handoff pending and no user seek.
  const observe = (): boolean => {
    const c = cfg.current
    if (c.rate !== 1 || !(args.isCurrentVideo?.() ?? true)) return false
    const key = playbackVideoKey(c.video)
    const changed = key !== expectedKey
    if (changed) {
      if (!clockVideo || !c.video || playbackBindingKey(clockVideo, 0) !== playbackBindingKey(c.video, 0)) return false
      expectedKey = key
      clockVideo = c.video
      handoff.complete()
    }
    if (!ownsPublish) {
      if (c.seekRevision !== lastSeekRevision) {
        lastSeekRevision = c.seekRevision
        startPlay(true)
        return false
      }
      return true
    }
    const state = handoff.observe(c.playheadMs, c.seekRevision)
    if (state === 'seek') { startPlay(true); return false }
    return changed || state === 'continue'
  }
  const syncFromMediaTime = (now: number, mediaTime: number, presented = false) => {
    if (stopped || !observe()) return
    const vid = cfg.current.video
    if (presented && vid && largeOriginal()) {
      // A target frame may arrive before seeked. It is usable for recovery
      // only once the same seek has landed, never to advance the clock.
      const sourceMs = mediaTime * 1000
      const tolerance = cfg.current.frameMs * 2
      if (!ready && Math.abs(sourceMs - seekTargetMs) <= tolerance) earlyFrameMs = sourceMs
      if (recovery && Math.abs(sourceMs - seekTargetMs) <= tolerance
        && sourceMs > recovery.fromMs + tolerance && seekOrigin.revision === cfg.current.seekRevision
        && seekOrigin.key === expectedKey) recovery.presentedTarget = true
      if (ready && !v.seeking && sourceMs > presentedMs && Math.abs(sourceMs - v.currentTime * 1000) <= 250) {
        presentedMs = sourceMs
        presentedAt = now
      }
    }
    if (vid && mediaTime * 1000 >= vid.srcInMs - cfg.current.frameMs
      && acceptPlaybackFrame(expectedKey, vid, mediaTime * 1000, v.currentTime * 1000, ready, v.seeking, cfg.current.frameMs,
        vid.srcInMs + (Math.max(vid.startMs + vid.durMs, cfg.current.continuousEndMs ?? 0) - vid.startMs) * vid.speed)) {
      const mediaMs = Math.max(timelineMsAtSourcePosition(vid, mediaTime * 1000), vid.startMs)
      // With sparse callbacks require progress beyond the seek write.
      const still = args.still?.current
      if (still && (presented || mediaTime * 1000 > seekTargetMs + cfg.current.frameMs)
        && mediaTime * 1000 >= vid.srcInMs && mediaTime * 1000 < vid.srcOutMs
        && !v.error && !v.paused && canStartPreviewMedia(v.readyState)) still.presented()
      monitor.sample(mediaMs, clock.position(now), now, v.seeking, v.paused)
    }
  }
  const onFrame: VideoFrameCallback = (now, meta) => {
    if (stopped) return
    mediaTimingCapability.frameCallbacks = true
    lastFrameAt = now
    syncFromMediaTime(now, meta.mediaTime, true)
    rafId = callbacks.request(onFrame)
  }
  const fallbackTick = (now: number) => {
    if (stopped) return
    // Runs every animation frame, also for an ended, paused or failed element:
    // it notices a seek that cancels a handoff and keeps the timeline moving.
    if (!v.paused && v.readyState >= 2 && now - lastFrameAt > 250) syncFromMediaTime(now, v.currentTime)
    if (!stopped && observe()) {
      if (ownsPublish) emitTick(now, clock.position(now))
      if (!recovering(now) && monitor.resyncDue(now, !!v.error) && !advancingOriginal(now)) resync()
    }
    if (!stopped) fallbackRaf = scheduler.requestFrame(fallbackTick)
  }
  const onReady = () => { if (!initialised) startPlay(false) }
  const onEnded = () => {
    if (!ownsPublish || !observe()) return
    const c = cfg.current
    if (c.video && v.ended && acceptPlaybackFrame(expectedKey, c.video, v.currentTime * 1000, v.currentTime * 1000, ready, v.seeking, c.frameMs)
      && v.currentTime * 1000 >= c.video.srcOutMs - c.frameMs * 2) {
      const now = scheduler.now()
      emitTick(now, Math.max(clock.position(now), c.video.startMs + c.video.durMs))
    }
  }
  v.addEventListener('canplay', onReady)
  v.addEventListener('seeked', onSeeked)
  v.addEventListener('ended', onEnded)
  if (v.readyState >= 2) startPlay(false)
  rafId = callbacks.request(onFrame)
  fallbackRaf = scheduler.requestFrame(fallbackTick)
  return () => {
    stopped = true
    v.removeEventListener('canplay', onReady)
    v.removeEventListener('seeked', onSeeked)
    v.removeEventListener('ended', onEnded)
    callbacks.cancel(rafId)
    scheduler.cancelFrame(fallbackRaf)
    const c = cfg.current
    const continuing = c.rate === 1 && c.seekRevision === initialSeekRevision
      && clockVideo && c.video && continuesInPlace(clockVideo, c.video, c.frameMs)
      && (args.isCurrentVideo?.() ?? true)
    if (!continuing) v.pause()
  }
}
