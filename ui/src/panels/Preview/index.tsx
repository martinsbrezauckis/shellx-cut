// Preview monitor playback; render-only monitor chrome stays in sibling modules.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { baseVideoTrackId, isTrackLocked } from '../../lib/layerStack'
import { matchesAction } from '../../lib/keymap'
import { shouldIgnoreGlobalShortcut } from '../../lib/dom'
import { frameUrl, type ClipTransform, type Project } from '../../lib/client'
import { publishUserActionMessage, runUserVerb } from '../../lib/userActionFeedback'
import { isFfmpegMissing, type DoctorReport } from '../../lib/doctor'
import { Button } from '../../ds/controls'
import { TransformHandles } from './TransformHandles'
import { MaskOverlay, type MaskShape, type MaskGeometry } from './MaskOverlay'
import PreviewEmptyState from './PreviewEmptyState'
import { CaptionText, OverlayVideo, PendingBaseFrame, usePlaybackStill } from './PreviewLayers'
import PreviewExactReview from './PreviewExactReview'
import PreviewMonitorOverlay from './PreviewMonitorOverlay'
import PreviewTransport, { type Rate } from './PreviewTransport'
import PreviewContextMenu from './PreviewContextMenu'
import { monitorAudioResyncTarget, shouldSeekMonitorAudio } from './audioSync'
import { useEditorMediaElement } from '../../lib/useEditorMediaElement'
import { activeBaseAssetId, activeVideo, baseTransformStyle, canPlayPreviewVideo, previewFrameMs, RVFC_SUPPORTED, videoFrameCallbacks } from './model'
import { PreviewFrameError, PreviewOfflineOverlays, PreviewOfflineStage, usePreviewOfflineMedia } from './PreviewOffline'
import { StagePoster, usePreviewToolRevision, type PreviewFrameFailure } from './PreviewPoster'
import { usePreviewExportActions } from './usePreviewExportActions'
import { usePreviewAudioMeter } from './usePreviewAudioMeter'
import { usePreviewMonitorMix } from './usePreviewMonitorMix'
import { usePreviewViewOptions } from './usePreviewViewOptions'
import { previewPlaybackCleanupPosition, previewPlaybackClockPosition, useVoiceoverPlayback } from './useVoiceoverPlayback'
import { GuideOverlay } from './GuideOverlay'
import { useContainBox } from './useContainBox'
import { dragTransform } from './effectiveTransform'
import { events } from '../../lib/events'
import {
  openVideoToolsGuide,
  openVideoToolsSettings,
  recheckVideoTools,
} from '../../lib/videoToolsSetup'
import { nextPlaybackBoundaryMs, playbackVideoKey, playbackBindingKey, PlaybackSeekTracker, PlaybackSessionClock } from './playbackClock'
import { runFreeRunClock } from './freeRunClock'
import { pausedSourceInfo } from './pausedColor'
import { posterChip } from './posterChip'
import { useReleasedMediaRef } from './mediaElementRelease'
import { useProjectSessionFence } from '../../ds/inputs/ProjectSessionFence'
import { activeMediaScope } from '../../lib/mediaScope'
import { BaseVideoDeck } from './BaseVideoDeck'
import { useEndFrame, usePlayingProxy, useProxyPriority } from './useCutFrame'
import { ComposedFrameOverlay } from './ComposedFrameOverlay'
import { hiddenInLivePreview, livePreviewNotice } from './livePreviewCoverage'
import { EMPTY_DECK, nextDeck, upcomingBaseVideo, continuousBaseVideoEnd } from './baseDeckPlan'
import { PreviewDecodeNotice, usePreviewDecodeHealth } from './usePreviewDecodeHealth'
import { useTimeDisplay } from '../../lib/timedisplay'
import { contentExtentMs, imageAssetIds, timecode } from '../Timeline/layout'
import {
  baseGradeAt,
  composedFrameOnTop,
  gradeFilter,
  liveBaseGap,
  resolveCaptions,
  resolveOverlays,
  resolveUpcomingOverlays,
  stageAspect,
  shouldUseLivePreviewSurface,
} from './composite'
import './preview.css'
import { canCoverTitleStartup, useLiveOverlayDrawn, useTitleStartupCover } from './useOverlayStartup'
export interface PreviewProps {
  project: Project | null
  doctor?: DoctorReport | null
  playheadMs: number
  /** Playhead change from transport/playback → App dispatches ui.playhead. */
  onSeek: (atMs: number) => void
  /** Playback clock position; ignored when an explicit seek newer than `observedSeekRevision` exists. */
  onPlaybackSeek: (atMs: number, observedSeekRevision: number) => boolean
  seekRevision: number
  /**
   * The latest applied op id, used as a cache-bust token on the /api/frame
   * poster. The composed frame at a given at_ms changes whenever the timeline
   * changes (a cut shifts what source frame lands there), but the URL otherwise
   * stays identical → the browser would serve a stale cached frame. Threading
   * the head op id forces a re-fetch exactly when the edit changes. Empty string
   * when no ops yet (no cuts → no staleness).
   */
  headOpId?: string
  /** Currently-selected clip ids — the "Render section" action
   * renders the EXACT composite over the selected clips' span. */
  selectedClipIds?: string[]
  /** Explicit export span [in,out] painted on the ruler — the EXACT range "Save
   * as clip" exports. Takes precedence over a clip selection; null = nothing
   * selected (the Section button is then disabled — no implicit 30s fallback). */
  exportRange?: [number, number] | null
}
const isObject = (v: unknown): v is object => v !== null && typeof v === 'object'
const isTitleAlign = (v: unknown): v is 'left' | 'center' | 'right' => v === 'left' || v === 'center' || v === 'right'
const isRedactMode = (v: unknown): v is 'blur' | 'pixelate' | 'box' => v === 'blur' || v === 'pixelate' || v === 'box'
const isMaskShape = (v: unknown): v is MaskShape => v === 'rect' || v === 'ellipse' || v === 'polygon'
export default function Preview({ project, doctor = null, playheadMs, onSeek, onPlaybackSeek, seekRevision, headOpId, selectedClipIds, exportRange }: PreviewProps) {
  const [rate, setRate] = useState<Rate>(0)
  const [showSpinner, setShowSpinner] = useState(false)
  // COMPOSED mode (usePreviewViewOptions, ON by default and remembered): while
  // paused the engine's exact composed frame (/api/frame?compose=1: titles,
  // effects, fades, grades) covers the live proxy preview. The transport toggle,
  // ui.preview (agents) and a visual edit (cut:show-composed) set it.
  // #193b: a DRAGGABLE ghost of the title the Title drawer is placing (free mode). The
  // drawer broadcasts {x,y,text,align}; we render it on the frame and send back x/y as the
  // user drags — so a title is positioned directly on the picture, not an abstract pad.
  const [titleGhost, setTitleGhost] = useState<
    { x: number; y: number; text: string; align: 'left' | 'center' | 'right' } | null
  >(null)
  // Privacy draw-region (Inspector "Draw region"): when ARMED the Inspector
  // sends {clip, mode}; the user then drags a box on the stage. We capture the
  // drag in NORMALIZED stage fractions (0..1 of the letterboxed frame) and, on
  // pointer-up, fire edit.redact {shape:'rect', points:[[x0,y0],[x1,y1]], mode}.
  // redactArm = the armed target (null = idle); drawBox = the live drag rect.
  const [redactArm, setRedactArm] = useState<{ clip: string; mode: 'blur' | 'pixelate' | 'box' } | null>(null)
  const [drawBox, setDrawBox] = useState<{ x0: number; y0: number; x1: number; y1: number } | null>(null)
  const drawingRef = useRef(false)
  // Region-MASK draw (Mask drawer, Q2): the drawer arms {active, clip, shape, nonce};
  // the user then draws/edits a rect/ellipse/polygon on the stage (Preview/MaskOverlay,
  // the TransformHandles pattern). MaskOverlay owns the geometry and reports it back via
  // cut:mask-geometry; the drawer's Apply fires edit.add_mask. `nonce` (bumped on the
  // drawer's "Clear shape") keys a fresh overlay so the drawn shape resets. null = idle.
  const [maskArm, setMaskArm] = useState<{ clip: string; shape: MaskShape; nonce: number } | null>(null)
  // Source files that failed to decode in <video> (raw / unsupported
  // codec) — once a source errors, stop offering it and use the poster until its
  // proxy lands. Keyed by asset id; only genuine decode/format errors land here
  // (transient network errors don't, so a blip doesn't permanently disable preview).
  const [failedSources, setFailedSources] = useState<Set<string>>(() => new Set())
  // Reset decode-failure memory when the OPEN PROJECT changes: a same-id asset in a
  // different project must not inherit the old project's failure, and this clears the
  // stale-source state left over from a project switch (the /api/source transient).
  const projectKey = project?.name ?? null
  const mediaScope = activeMediaScope()
  const stageScope = `${useProjectSessionFence()?.rendered ?? ''}|${mediaScope}`
  useEffect(() => {
    setFailedSources(new Set())
  }, [stageScope])
  // A system that cannot decode the H.264 proxies at all is named on the monitor.
  const { problem: decodeProblem, reporter: decodeReporter } = usePreviewDecodeHealth(doctor?.os, stageScope)
  // The decoder assigned to the playhead (null in a base-track gap).
  const videoRef = useRef<HTMLVideoElement | null>(null)
  // --- timeline audio monitoring --------------------------------------------
  // The base + overlay <video>s are MUTED (a single proxy clip's embedded track
  // is NOT the timeline mix), so the live preview was silent while
  // the export includes audio. Render the FULL timeline mix once (export.audio —
  // the SAME audio graph as render.final: per-track gains/fades/speed/ducking, so
  // it's WYSIWYG with the export) and play it through a hidden <audio> synced to
  // the playhead. Cached by the head op id (the edit version) → re-rendered lazily
  // on the next play after an edit. v1 = audio during 1× forward play (+ a drift
  // nudge to the authoritative video playhead); shuttle/reverse play stay silent.
  const audioRef = useRef<HTMLAudioElement>(null)
  const releasedAudioRef = useReleasedMediaRef(audioRef)
  const [audioOn, setAudioOn] = useState(true)
  const lastAudioResyncAt = useRef(0)
  const { meterAnalyser, setupMeter } = usePreviewAudioMeter(audioRef)
  const ffmpegMissing = isFfmpegMissing(doctor)
  const openVideoToolsSetup = useCallback(openVideoToolsSettings, [])
  useEffect(() => {
    const onFocus = () => {
      rootRef.current?.scrollIntoView({ block: 'nearest' })
      rootRef.current?.focus({ preventScroll: true })
    }
    document.addEventListener('cut:focus-preview', onFocus)
    return () => document.removeEventListener('cut:focus-preview', onFocus)
  }, [])
  // #193b: receive the Title drawer's live placement → show/hide the draggable ghost.
  useEffect(() => {
    const onPlace = (e: Event) => {
      if (!(e instanceof CustomEvent) || !isObject(e.detail)) {
        setTitleGhost(null)
        return
      }
      const d = e.detail
      const active = 'active' in d && d.active === true
      const x = 'x' in d && typeof d.x === 'number' ? d.x : 0.5
      const y = 'y' in d && typeof d.y === 'number' ? d.y : 0.85
      const text = 'text' in d && typeof d.text === 'string' ? d.text : 'Title'
      const align = 'align' in d && isTitleAlign(d.align) ? d.align : 'center'
      setTitleGhost(
        active
          ? { x, y, text, align }
          : null,
      )
    }
    document.addEventListener('cut:title-place', onPlace)
    return () => document.removeEventListener('cut:title-place', onPlace)
  }, [])
  // Drag the ghost over the stage → normalized x/y back to the Title drawer.
  const onTitleGhostDrag = useCallback((e: React.PointerEvent) => {
    const r = stageRef.current?.getBoundingClientRect()
    if (!r || r.width === 0 || r.height === 0) return
    const x = Math.min(1, Math.max(0, (e.clientX - r.left) / r.width))
    const y = Math.min(1, Math.max(0, (e.clientY - r.top) / r.height))
    document.dispatchEvent(new CustomEvent('cut:title-place-move', { detail: { x, y } }))
  }, [])
  // Arm/disarm draw-region mode from the Inspector's "Draw region" toggle.
  // detail = {active:true, clip, mode} to arm, {active:false} to disarm. Clears
  // any half-drawn box when disarmed so a cancel leaves no ghost.
  useEffect(() => {
    const onArm = (e: Event) => {
      const d = e instanceof CustomEvent && isObject(e.detail) ? e.detail : null
      const active = d && 'active' in d && d.active === true
      const clip = d && 'clip' in d && typeof d.clip === 'string' ? d.clip : ''
      const mode = d && 'mode' in d && isRedactMode(d.mode) ? d.mode : 'blur'
      if (active && clip) {
        setRedactArm({ clip, mode })
      } else {
        setRedactArm(null)
        setDrawBox(null)
        drawingRef.current = false
      }
    }
    document.addEventListener('cut:redact-draw', onArm)
    return () => document.removeEventListener('cut:redact-draw', onArm)
  }, [])
  // Arm/disarm the region-MASK draw from the Mask drawer. detail = {active:true, clip,
  // shape, nonce} arms (or re-arms with a new shape / cleared shape); {active:false}
  // disarms. Mirrors the redact arm above; MaskOverlay (keyed by clip+shape+nonce)
  // resets its geometry on any change.
  useEffect(() => {
    const onArm = (e: Event) => {
      const d = e instanceof CustomEvent && isObject(e.detail) ? e.detail : null
      const active = d && 'active' in d && d.active === true
      const clip = d && 'clip' in d && typeof d.clip === 'string' ? d.clip : ''
      const shape = d && 'shape' in d && isMaskShape(d.shape) ? d.shape : 'rect'
      const nonce = d && 'nonce' in d && typeof d.nonce === 'number' ? d.nonce : 0
      if (active && clip) setMaskArm({ clip, shape, nonce })
      else setMaskArm(null)
    }
    document.addEventListener('cut:mask-draw', onArm)
    return () => document.removeEventListener('cut:mask-draw', onArm)
  }, [])
  /** Map a clientX/Y to NORMALIZED fractions of the LETTERBOXED frame. The
   *  stageRef element IS the contain-fitted frame box (its rect already excludes
   *  the black letterbox bars), so (clientX - rect.left)/rect.width is exactly
   *  the frame-space X fraction. Clamped to [0,1] so a drag off-frame still
   *  yields valid coords. */
  const stageFrac = useCallback((clientX: number, clientY: number): { x: number; y: number } | null => {
    const r = stageRef.current?.getBoundingClientRect()
    if (!r || r.width === 0 || r.height === 0) return null
    return {
      x: Math.min(1, Math.max(0, (clientX - r.left) / r.width)),
      y: Math.min(1, Math.max(0, (clientY - r.top) / r.height)),
    }
  }, [])

  // Drag lifecycle on the stage while a redact draw is ARMED. down = anchor the
  // box; move = grow it; up = commit. Coordinates are normalized frame fractions
  // throughout (no px stored), so the box is resolution-independent.
  const onRedactDown = useCallback((e: React.PointerEvent) => {
    if (!redactArm) return
    const p = stageFrac(e.clientX, e.clientY)
    if (!p) return
    e.preventDefault()
    e.currentTarget.setPointerCapture(e.pointerId)
    drawingRef.current = true
    setDrawBox({ x0: p.x, y0: p.y, x1: p.x, y1: p.y })
  }, [redactArm, stageFrac])
  const onRedactMove = useCallback((e: React.PointerEvent) => {
    if (!drawingRef.current) return
    const p = stageFrac(e.clientX, e.clientY)
    if (!p) return
    setDrawBox((b) => (b ? { ...b, x1: p.x, y1: p.y } : b))
  }, [stageFrac])
  const onRedactUp = useCallback((e: React.PointerEvent) => {
    if (!drawingRef.current) return
    drawingRef.current = false
    try { e.currentTarget.releasePointerCapture(e.pointerId) } catch { /* not captured */ }
    const arm = redactArm
    const b = drawBox
    setDrawBox(null)
    if (!arm || !b) return
    // Normalize corners to top-left / bottom-right and reject a too-small box (a
    // stray click, not a drag) — < ~2% of frame in either axis.
    const x0 = Math.min(b.x0, b.x1), y0 = Math.min(b.y0, b.y1)
    const x1 = Math.max(b.x0, b.x1), y1 = Math.max(b.y0, b.y1)
    if (x1 - x0 < 0.02 || y1 - y0 < 0.02) {
      document.dispatchEvent(new CustomEvent('cut:redact-draw-done', { detail: { ok: false } }))
      return
    }
    const points: [number, number][] = [
      [+x0.toFixed(4), +y0.toFixed(4)],
      [+x1.toFixed(4), +y1.toFixed(4)],
    ]
    // box mode uses a solid fill — give it 0 strength (no blur radius); blur/
    // pixelate get a sensible default radius the engine clamps.
    const strength = arm.mode === 'blur' ? 25 : arm.mode === 'pixelate' ? 16 : 0
    void runUserVerb('edit.redact', {
      clip: arm.clip,
      shape: 'rect',
      points,
      mode: arm.mode,
      strength,
      rationale: `inspector: redact ${arm.mode} drawn region`,
    }, 'Could not obscure the drawn region.').then((r) => {
      if (r?.ok) document.dispatchEvent(new CustomEvent('cut:show-composed'))
      document.dispatchEvent(new CustomEvent('cut:redact-draw-done', { detail: { ok: Boolean(r?.ok) } }))
    })
  }, [redactArm, drawBox])

  // Honest "building proxy..." indicator. The import chain emits a
  // coarse milestone (message "proxy" at 0.3) when it ENTERS the proxy encode and
  // moves to "transcribe"/"perception"/"done" when it leaves — make_proxy itself
  // runs as one blocking call with no sub-progress, so we show an INDETERMINATE
  // "building" state (the pulsing dot), never a fake stuck percentage. Global (any
  // import's proxy step), which fits the common "import one heavy file" flow.
  const [proxyBuilding, setProxyBuilding] = useState(false)
  useEffect(() => {
    return events.onEvent((ev) => {
      if (ev.type !== 'job_progress') return
      const m = ev.message ?? ''
      // A proxy-building job that ENDS (done, failed or cancelled) ends the dot:
      // the engine's terminal flag says so, not the wording of its last message.
      if (ev.terminal && (ev.kind === 'import_chain' || ev.kind === 'proxy')) setProxyBuilding(false)
      else if (m === 'proxy') setProxyBuilding(true)
      else if (m === 'transcribe' || m === 'perception' || m.startsWith('done')) setProxyBuilding(false)
    })
  }, [])

  // Stop at the real content end, excluding the minimum editing canvas.
  const durationMs = useMemo(() => contentExtentMs(project), [project])
  const fps = project?.settings.fps ?? 30
  const frameMs = 1000 / fps
  const timeMode = useTimeDisplay() // shared ms/frames/SMPTE readout (toggle in the timeline)
  const selectedVideo = useMemo(
    () => activeVideo(project, playheadMs, failedSources),
    [project, playheadMs, failedSources, mediaScope],
  )
  const { video, preparing, onReady } = usePlayingProxy(selectedVideo, stageScope, rate, seekRevision)
  const hasAssets = !!project && Object.keys(project.assets).length > 0
  const monitorRef = useRef<HTMLDivElement>(null)
  const stageRef = useRef<HTMLDivElement>(null)
  const rootRef = useRef<HTMLElement>(null)
  const { isFullscreen, toggleFullscreen, guides, cycleGuides, setGuideMode, composed, setComposed } = usePreviewViewOptions(rootRef)
  useEffect(() => {
    // ui.view {preview_sound, guides} relayed by the UI command controller.
    const onView = (e: Event) => {
      if (!(e instanceof CustomEvent)) return
      if (typeof e.detail?.sound === 'boolean') setAudioOn(e.detail.sound)
      if (e.detail?.guides) setGuideMode(e.detail.guides)
    }
    document.addEventListener('cut:set-preview-view', onView)
    return () => document.removeEventListener('cut:set-preview-view', onView)
  }, [setGuideMode])
  useEffect(() => {
    const onShow = () => setComposed(true)
    // ui.preview {composed} relayed by the UI command controller.
    const onSet = (e: Event) => {
      if (e instanceof CustomEvent && typeof e.detail?.composed === 'boolean') setComposed(e.detail.composed)
    }
    document.addEventListener('cut:show-composed', onShow)
    document.addEventListener('cut:set-preview-composed', onSet)
    return () => {
      document.removeEventListener('cut:show-composed', onShow)
      document.removeEventListener('cut:set-preview-composed', onSet)
    }
  }, [setComposed])
  // While dragging an overlay's on-canvas handles, the LIVE transform (so the
  // overlay <video> + the handle box move together before the edit.transform commit).
  const [dragOverride, setDragOverride] = useState<{ clipId: string; transform: (ClipTransform & { opacity: number }) } | null>(null)
  const imageAssets = useMemo(() => imageAssetIds(project), [project])
  // COMPOSED playback must remain a playback surface. Exact engine frames stay
  // authoritative while paused/scrubbing; while the clock runs, the existing
  // GPU/DOM composite presents the base proxy, grade, overlays, and captions in
  // real time. Otherwise one synchronous FFmpeg/JPEG render gates every visible
  // frame and a simple brightness edit can make playback look frozen on macOS.
  const primaryTrackId = useMemo(() => baseVideoTrackId(project?.tracks ?? []), [project])
  const aspect = useMemo(() => stageAspect(project), [project])
  const stageBox = useContainBox(monitorRef, aspect)
  const projectHeight = project?.settings.height ?? 1080
  // Overlay video layers above the base, caption clips, and the base clip's
  // grade (CSS-approximated). During COMPOSED playback these keep the monitor
  // responsive; when playback stops, the exact composed poster replaces them.
  const { overlays, dropped: overlaysDropped } = useMemo(
    () => resolveOverlays(project, playheadMs, primaryTrackId, imageAssets),
    [project, playheadMs, primaryTrackId, imageAssets, mediaScope],
  )
  const { unavailableOnStage, changedInEdit, onlineOverlays, offlineOverlays, refresh: refreshOfflineMedia,
    relinkAsset, relinkingAssetId, acceptChangedAsset, offlineAssetIds, changedAssetIds } = usePreviewOfflineMedia(project, playheadMs, overlays)
  const mixProjectKey = project?.project_identity?.origin_path_sha256 ?? projectKey
  const { usableMixUrl, mixBusy, mixPending, mixProblem } = usePreviewMonitorMix(audioRef, mixProjectKey, headOpId, audioOn, rate, changedInEdit)
  const mediaMixSrc = useEditorMediaElement(audioRef, usableMixUrl, message => {
    publishUserActionMessage(message, { source: 'preview-audio', code: 'media_connection_failed' })
  })
  // The live stage stays mounted, paused or playing (see composite.ts); a gap in
  // the base track is live while playing and while overlay clips show there.
  // The exact composed frame is drawn on top while COMPOSED is on and paused.
  const baseGap = liveBaseGap(hasAssets && !video && activeBaseAssetId(project, playheadMs) === null, rate, overlays.length)
  const showVideo = !unavailableOnStage && shouldUseLivePreviewSurface((!!video && !imageAssets.has(video.assetId)) || baseGap)
  const composedOnTop = composedFrameOnTop(composed, rate, showVideo) && hasAssets && offlineOverlays.length === 0
  // Only an exact frame already on screen may hide the live preview in ui.state.
  const [composedShown, setComposedShown] = useState(false)
  const [visibleBaseKind, setVisibleBaseKind] = useState<'source' | 'proxy' | null>(null)
  // A new deck must report its own first picture after leaving the end poster.
  useLayoutEffect(() => { if (!showVideo) setVisibleBaseKind(null) }, [showVideo])
  const exactOnScreen = showVideo && rate === 0 && composedShown
  // Elements the live picture leaves out at the playhead; said on the picture
  // whenever the live picture is what the person sees.
  // Overlay clips whose element has really shown a picture in this webview.
  const { drawn: liveDrawn, onDrawn: onLiveDrawn } = useLiveOverlayDrawn(stageScope)
  const { copies: titleCopies, eligible: playCoverEligible, onCopyShown: onTitleCopyShown } = useTitleStartupCover(rate)
  const hiddenLive = useMemo(() => hiddenInLivePreview(project, playheadMs, imageAssets, liveDrawn), [project, playheadMs, imageAssets, liveDrawn])
  const liveBaseVideo = showVideo && !!video && !imageAssets.has(video.assetId) ? video : null
  const { still, playingStill, eligible, pending } = usePlaybackStill(liveBaseVideo, project, playheadMs, exactOnScreen)
  const proxyPriority = useProxyPriority(preparing, playingStill)
  const upcoming = useMemo(
    () => {
      const next = showVideo ? upcomingBaseVideo(project, playheadMs, failedSources) : null
      return next && !offlineAssetIds.has(next.assetId) && !changedAssetIds.has(next.assetId) ? next : null
    },
    [showVideo, project, playheadMs, failedSources, offlineAssetIds, changedAssetIds, mediaScope],
  )
  const deckRef = useRef({ scope: stageScope, deck: EMPTY_DECK })
  const standby = preparing ?? upcoming
  const previousDeck = deckRef.current.scope === stageScope ? deckRef.current.deck : EMPTY_DECK
  const deck = showVideo ? nextDeck(previousDeck, liveBaseVideo, standby, frameMs, rate === 0) : EMPTY_DECK
  deckRef.current = { scope: stageScope, deck }
  const upcomingOverlays = useMemo(
    () => (showVideo ? resolveUpcomingOverlays(project, playheadMs, primaryTrackId, imageAssets, overlays)
      .filter((layer) => !offlineAssetIds.has(layer.assetId) && !changedAssetIds.has(layer.assetId)) : []),
    [showVideo, project, playheadMs, primaryTrackId, imageAssets, overlays, offlineAssetIds, changedAssetIds],
  )
  const onSourceError = useCallback((id: string) => {
    setFailedSources((s) => (s.has(id) ? s : new Set(s).add(id)))
    void refreshOfflineMedia()
  }, [refreshOfflineMedia])
  const captions = useMemo(() => resolveCaptions(project, playheadMs), [project, playheadMs])
  const baseGrade = useMemo(
    () => baseGradeAt(project, playheadMs, primaryTrackId, imageAssets),
    [project, playheadMs, primaryTrackId, imageAssets],
  )
  const baseFilter = gradeFilter(baseGrade)
  // Free-run applies only to forward 1× play of a mounted <video>. rVFC is the
  // primary clock; a watchdog below falls back to currentTime when a source codec
  // plays but does not deliver frame callbacks. Reverse/shuttle and composed/
  // poster modes use the seek-driven rAF clock below.
  const canFreeRun = showVideo && RVFC_SUPPORTED && !!video && canPlayPreviewVideo(rate, video.reverse, video.freezeAtMs)
  const playbackSrcKey = canFreeRun && video ? playbackBindingKey(video, deck.front) : null
  // A run keeps its end across ordinary pieces. Explicit seeks and edits
  // recalculate it, including a seek across a gap with the same source offset.
  const continuousEndMs = useMemo(() => canFreeRun ? continuousBaseVideoEnd(project, video, failedSources, frameMs) ?? undefined : undefined, [project, playbackSrcKey, seekRevision, failedSources, frameMs])

  // cfg ref: the playback clock + key handler read current values without
  // re-binding (same configRef pattern as the Timeline gestures). `video`
  // carries the active clip placement so the rVFC clock maps presented source
  // time → timeline position without re-subscribing each frame.
  const { playback: voiceoverPlayback, outUnconfirmed } = useVoiceoverPlayback({ playheadMs, durationMs, rate, onSeek, setRate })
  const cfg = useRef({ playheadMs, durationMs, frameMs, onSeek, onPlaybackSeek, seekRevision, rate, video, voiceoverPlayback, continuousEndMs, nextVideoStartMs: upcoming?.startMs ?? null })
  cfg.current = { playheadMs, durationMs, frameMs, onSeek, onPlaybackSeek, seekRevision, rate, video, voiceoverPlayback, continuousEndMs, nextVideoStartMs: upcoming?.startMs ?? null }
  const sessionClockRef = useRef<PlaybackSessionClock | null>(null)
  const lastAudioSeekRevision = useRef(seekRevision)
  const livePlayheadMs = useCallback(() => {
    const c = cfg.current
    const sc = sessionClockRef.current
    return sc ? sc.syncExternal(c.playheadMs, c.seekRevision, performance.now(), c.rate) : c.playheadMs
  }, [])
  // Single continuous PlaybackSessionClock owns real-time timeline progress
  // for the whole active playback session (`rate` / `voiceoverPlayback`). Cuts,
  // gaps, asset switches, and slow decoders never reset or stall it. When
  // forward 1x live video is mounted (`canFreeRun`), `runFreeRunClock` syncs
  // the active <video> element against `sessionClock` and recovers stalls.
  useEffect(() => {
    if (rate === 0) {
      sessionClockRef.current = null
      return
    }
    const tracker = new PlaybackSeekTracker(cfg.current.playheadMs, cfg.current.seekRevision)
    const clock = new PlaybackSessionClock(cfg.current.playheadMs, performance.now(), cfg.current.rate, cfg.current.seekRevision)
    sessionClockRef.current = clock
    let raf = 0
    const tick = (now: number) => {
      const c = cfg.current
      if (tracker.external(c.playheadMs, c.seekRevision)) clock.reanchor(c.playheadMs, now, c.rate, c.seekRevision)
      const rawPos = clock.position(now)
      const position = previewPlaybackClockPosition(rawPos, c.durationMs, c.voiceoverPlayback, c.rate)
      // Rounding can publish the half-open endpoint a fraction of a
      // millisecond early. Stop in that same tick, before the deck disappears.
      if (position.stop || (c.rate === 1 && !c.voiceoverPlayback && position.positionMs === c.durationMs)) {
        if (c.rate === 1) captureEndFrame()
        clock.markPublished(now, position.positionMs)
        c.onPlaybackSeek(tracker.published(position.positionMs), c.seekRevision)
        setRate(0)
        return
      }
      const boundary = nextPlaybackBoundaryMs(c.rate, c.video, c.nextVideoStartMs)
      if (clock.shouldPublish(now, position.positionMs, boundary)) {
        clock.markPublished(now, position.positionMs)
        c.onPlaybackSeek(tracker.published(position.positionMs), c.seekRevision)
      }
      raf = requestAnimationFrame(tick)
    }
    raf = requestAnimationFrame(tick)
    return () => {
      cancelAnimationFrame(raf)
      sessionClockRef.current = null
      const c = cfg.current
      const raw = tracker.external(c.playheadMs, c.seekRevision) ? c.playheadMs : clock.position(performance.now())
      const position = previewPlaybackCleanupPosition(raw, c.durationMs, voiceoverPlayback, c.voiceoverPlayback)
      if (position !== null) c.onPlaybackSeek(position, c.seekRevision)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rate, voiceoverPlayback])

  useEffect(() => {
    if (rate === 0) return
    const v = videoRef.current
    const sessionClock = sessionClockRef.current
    const callbacks = v ? videoFrameCallbacks(v) : null
    if (proxyPriority || !canFreeRun || !v || !callbacks || !sessionClock) return
    return runFreeRunClock({
      video: v, still,
      callbacks,
      expectedKey: playbackVideoKey(cfg.current.video),
      state: cfg,
      tracker: new PlaybackSeekTracker(cfg.current.playheadMs, cfg.current.seekRevision),
      sessionClock,
      publish: () => {},
      stop: () => setRate(0),
      isCurrentVideo: () => videoRef.current === v,
    })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rate, playbackSrcKey, voiceoverPlayback, proxyPriority])

  // --- preview <video> follows the playhead WHEN NOT free-running ------------
  // During forward 1× free-run the element owns currentTime (its own clock);
  // seeking it here would fight playback. The deck handles stopped frames.
  // This seek path is for running reverse, shuttle, and frozen clips.
  useEffect(() => {
    const v = videoRef.current
    if (!v || !video || canFreeRun || rate === 0) return
    const want = video.srcMs / 1000
    const sync = () => {
      if (v.readyState >= 1 && !v.seeking && Math.abs(v.currentTime - want) > frameMs / 2000) {
        try { v.currentTime = want } catch { /* not seekable yet */ }
      }
    }
    sync()
    v.addEventListener('loadedmetadata', sync)
    return () => v.removeEventListener('loadedmetadata', sync)
  }, [video, frameMs, canFreeRun, rate])

  // During playback let only one server-rendered frame load at a time. Hold
  // its address until it settles, then catch up to the latest playhead. Paused
  // seeks, edits and mode changes can replace a pending frame immediately.
  const [posterInFlight, setPosterInFlight] = useState<{ src: string; ms: number } | null>(null)
  const [posterFailed, setPosterFailed] = useState<PreviewFrameFailure | null>(null)
  const posterToolRevision = usePreviewToolRevision(doctor)
  const posterUrl = (ms: number) => `${frameUrl(ms, headOpId, composed)}&t=${posterToolRevision}`
  const heldPoster = rate !== 0 && posterInFlight && posterUrl(posterInFlight.ms) === posterInFlight.src
    ? posterInFlight : null
  const needsPoster = !unavailableOnStage && !showVideo && offlineOverlays.length === 0 && hasAssets
  const posterRequestMs = needsPoster ? heldPoster?.ms ?? previewFrameMs(playheadMs, durationMs, frameMs) : null
  const posterSrc = posterRequestMs === null ? null : heldPoster?.src ?? posterUrl(posterRequestMs)
  const endSrc = posterUrl(previewFrameMs(durationMs, durationMs, frameMs))
  const { endFrame, captureEndFrame, holdingEnd, heldHidden, releaseEndFrame } = useEndFrame({
    videoRef, clip: liveBaseVideo, overlays, rate,
    playheadMs, durationMs, frameMs, stageScope, seekRevision,
    hiddenLive, eligible: !captions.length && !overlaysDropped && !offlineOverlays.length && !dragOverride,
    posterSrc, endSrc,
    offlineAssetIds, changedAssetIds,
  })
  const atEnd = !!posterSrc && composed && rate === 0 && playheadMs === durationMs
  // The outgoing overlay is still shown on the commit that starts the poster request.
  const keepOverlay = atEnd && !holdingEnd && (composedShown || !!posterInFlight) && !offlineAssetIds.size && !changedAssetIds.size
  const pendingEnd = atEnd && (!!posterInFlight || keepOverlay)
  const onPosterBusy = () => {
    setPosterFailed(null)
    setShowSpinner(true)
    if (posterSrc && posterRequestMs !== null) setPosterInFlight({ src: posterSrc, ms: posterRequestMs })
  }
  const onPosterError = (failure: PreviewFrameFailure) => {
    setPosterFailed(failure)
    console.warn('[cut] preview frame failed', failure)
    onPosterSettled()
  }
  // Fast or cached frames must cancel the spinner before its timer fires.
  const spinnerTimer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const clearSpinnerTimer = () => { if (spinnerTimer.current) { clearTimeout(spinnerTimer.current); spinnerTimer.current = null } }
  const onPosterSettled = () => {
    releaseEndFrame()
    clearSpinnerTimer()
    setShowSpinner(false)
    setPosterInFlight(null)
  }
  // Acquire on a committed URL change, never on a clock tick. Play can
  // start on an already loaded URL, which will not fire another load event.
  useLayoutEffect(() => {
    setPosterInFlight(posterSrc && posterRequestMs !== null ? { src: posterSrc, ms: posterRequestMs } : null)
    setPosterFailed(null)
    if (!posterSrc) return
    clearSpinnerTimer()
    spinnerTimer.current = setTimeout(() => setShowSpinner(true), 150)
    return () => { clearSpinnerTimer(); setShowSpinner(false) }
  }, [posterSrc, posterRequestMs, stageScope])

  useEffect(() => {
    if (changedInEdit) setRate(0)
    lastAudioResyncAt.current = 0
  }, [mixProjectKey, changedInEdit])

  const syncAudioToClock = useCallback((a: HTMLAudioElement, snap: boolean, now = performance.now()) => {
    lastAudioSeekRevision.current = cfg.current.seekRevision
    const targetMs = livePlayheadMs()
    const targetS = targetMs / 1000
    if (snap) {
      if (shouldSeekMonitorAudio(a.currentTime, targetS)) { a.currentTime = targetS; lastAudioResyncAt.current = now }
      return
    }
    const target = monitorAudioResyncTarget({ audioTimeS: a.currentTime, playheadMs: targetMs, nowMs: now, lastResyncAtMs: lastAudioResyncAt.current })
    if (target != null) { a.currentTime = target; lastAudioResyncAt.current = now }
  }, [livePlayheadMs])

  // Play/pause the mix with the transport — 1× forward only (no audio scrub).
  useEffect(() => {
    const a = audioRef.current
    if (!a) return
    if (audioOn && usableMixUrl && rate === 1) {
      syncAudioToClock(a, true)
      void a.play().catch(() => {})
    } else {
      a.pause()
    }
  }, [rate, usableMixUrl, audioOn, syncAudioToClock])

  // Snap audio on explicit user seeks during 1× play and nudge real drift.
  useEffect(() => {
    const a = audioRef.current
    if (!a || !audioOn || !usableMixUrl || rate !== 1 || a.readyState < 1) return
    syncAudioToClock(a, seekRevision !== lastAudioSeekRevision.current)
  }, [playheadMs, seekRevision, rate, audioOn, usableMixUrl, syncAudioToClock])

  // --- transport actions ------------------------------------------------------
  const playPause = useCallback(() => { if (!changedInEdit) setRate((r) => (r === 0 ? 1 : 0)) }, [changedInEdit])
  /** J/L shuttle ladder: repeat presses double the rate up to 4×. */
  const shuttle = useCallback((dir: -1 | 1) => {
    if (changedInEdit) return
    setRate((r) => {
      const sameDir = Math.sign(r) === dir
      const mag = sameDir ? Math.min(4, Math.abs(r) * 2) : 1
      return (dir * mag) as Rate
    })
  }, [changedInEdit])
  const nudge = useCallback((frames: number) => {
    const c = cfg.current
    setRate(0)
    c.onSeek(Math.max(0, Math.min(c.durationMs, Math.round(c.playheadMs + frames * c.frameMs))))
  }, [])
  const seekTo = useCallback((ms: number) => {
    setRate(0)
    cfg.current.onSeek(Math.max(0, Math.min(cfg.current.durationMs, ms)))
  }, [])

  // --- GLOBAL transport keys -------------------------------------------------
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (shouldIgnoreGlobalShortcut(e)) return
      // Rail-scope convention (set by the review rail when focused).
      if (document.documentElement.dataset.cutKbscope === 'rail') return
      if (e.ctrlKey || e.metaKey || e.altKey) return
      // Transport actions consult the REMAPPABLE keymap (lib/keymap.ts) —
      // bindings read live so a remap in Settings applies instantly. Arrows/
      // Home/End are conventions, not preferences — they stay literal.
      if (matchesAction(e, 'preview.playPause')) playPause()
      else if (matchesAction(e, 'preview.shuttleBack')) shuttle(-1)
      else if (matchesAction(e, 'preview.shuttleFwd')) shuttle(1)
      else if (matchesAction(e, 'preview.stop')) setRate(0)
      else if (matchesAction(e, 'preview.fullscreen')) toggleFullscreen()
      else if (matchesAction(e, 'preview.guides')) cycleGuides()
      else {
        switch (e.key) {
          case 'ArrowLeft': nudge(e.shiftKey ? -10 : -1); break
          case 'ArrowRight': nudge(e.shiftKey ? 10 : 1); break
          case 'Home': seekTo(0); break
          case 'End': seekTo(cfg.current.durationMs); break
          default: return
        }
      }
      e.preventDefault()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [playPause, shuttle, nudge, seekTo, toggleFullscreen, cycleGuides])

  const {
    exact,
    exactBusy,
    exactNote,
    hasSection,
    saveBusy,
    snapBusy,
    snapNote,
    closeExactReview,
    renderSection,
    saveSection,
    snapFrame,
  } = usePreviewExportActions({ project, playheadMs, selectedClipIds, exportRange, setRate })

  // Commit an on-canvas transform drag (edit.transform) and flip to the COMPOSED
  // frame so the exact composite is visible. Clearing the override after the verb
  // returns avoids a one-frame jump back to the pre-drag position.
  const commitTransform = useCallback(async (clipId: string, t: (ClipTransform & { opacity: number })) => {
    const r = await runUserVerb('edit.transform', {
      clip: clipId,
      x: t.x,
      y: t.y,
      scale: t.scale,
      opacity: t.opacity,
      shape: t.shape,
      radius: t.radius,
      ring: t.ring,
      rationale: 'user: on-canvas transform',
    }, 'Could not move or resize this overlay.')
    setDragOverride(null)
    if (r?.ok) document.dispatchEvent(new CustomEvent('cut:show-composed'))
  }, [])
  // The selected overlays currently visible at the playhead → show their handles.
  const handleOverlays = useMemo(
    () => onlineOverlays.filter((o) => (selectedClipIds ?? []).includes(o.clipId)),
    [onlineOverlays, selectedClipIds],
  )

  const playing = rate !== 0
  const liveComposedPlayback = composed && (holdingEnd || (showVideo && playing))
  const baseKind = playingStill ? null : playing ? liveBaseVideo?.kind : liveBaseVideo && visibleBaseKind
  const liveOnScreen = showVideo && !playingStill && (liveBaseVideo === null || visibleBaseKind !== null)
  const waitingForBase = !playing && !!liveBaseVideo && !liveOnScreen && !exactOnScreen
  return (
    <section ref={rootRef} tabIndex={-1} className="panel pv-root" data-panel="preview" data-cut-panel="preview" data-cut-playing={playing ? 'true' : 'false'} data-cut-preview-sound={audioOn ? 'on' : 'off'} data-cut-preview-guides={guides} data-cut-voiceover-playback={voiceoverPlayback ? `${voiceoverPlayback.requestId}:${voiceoverPlayback.bridgeEpoch}` : undefined} data-cut-fullscreen={isFullscreen ? 'true' : 'false'}
      data-cut-preview-mode={composed ? 'composed' : 'live'}
      data-cut-preview-showing={exactOnScreen ? 'composed_frame' : liveOnScreen || holdingEnd ? 'live_preview' : posterSrc && !pendingEnd && !posterFailed ? (composed ? 'composed_frame' : 'source_frame') : 'none'}
      data-cut-preview-hidden={holdingEnd ? heldHidden.join(' ') : liveOnScreen && !exactOnScreen ? hiddenLive.join(' ') : ''}
      data-cut-preview-media={baseKind ? (baseKind === 'proxy' ? 'proxy' : 'original') : ''}>
      {/* Hidden timeline-audio element: the sole sound source — the preview
          <video>s are muted, so this plays the full mix synced to the playhead. */}
      <audio
        ref={releasedAudioRef}
        src={mediaMixSrc}
        preload="auto"
        data-cut-timeline-audio
        style={{ display: 'none' }}
        onPlay={setupMeter}
        onLoadedMetadata={() => {
          const a = audioRef.current
          if (a && audioOn && !changedInEdit && cfg.current.rate === 1) {
            syncAudioToClock(a, true)
            void a.play().catch(() => {})
          }
        }}
      />
      <div ref={monitorRef} className={`pv-monitor ${playing ? 'pv-monitor--playing' : ''}`} data-cut-monitor>
        {outUnconfirmed && <div className="pv-voiceover-out-warning" data-cut-voiceover-out-unconfirmed role="status">Automatic stop could not be confirmed. Use Stop or Cancel on the voiceover track.</div>}
        {ffmpegMissing && posterFailed?.error.code !== 'tool_missing' && (
          <div className="pv-setup" data-cut-preview-ffmpeg-setup role="status" aria-live="polite">
            <div className="pv-setup-copy">
              <strong>Video tools needed</strong>
              <span>Set up FFmpeg to preview, import, and export media.</span>
            </div>
            <div className="pv-setup-actions">
              <Button
                size="sm"
                data-cut-preview-install-ffmpeg
                onClick={openVideoToolsSetup}
                tooltip="Open Video processing in Settings to install or choose FFmpeg"
              >
                Open Settings
              </Button>
              <Button
                size="sm"
                data-cut-preview-ffmpeg-guide
                onClick={openVideoToolsGuide}
                tooltip="Open the FFmpeg setup guide"
              >
                Guide
              </Button>
              <Button
                size="sm"
                data-cut-preview-ffmpeg-recheck
                onClick={recheckVideoTools}
                tooltip="Check video tools again after installing FFmpeg"
              >
                Check again
              </Button>
            </div>
          </div>
        )}
        {decodeProblem && showVideo && <PreviewDecodeNotice problem={decodeProblem} />}
        {unavailableOnStage ? (
          <PreviewOfflineStage stageRef={stageRef} stageBox={stageBox} asset={unavailableOnStage}
            relinking={relinkingAssetId === unavailableOnStage.id} onRelink={relinkAsset} onUseNew={acceptChangedAsset} />
        ) : showVideo || posterSrc || offlineOverlays.length > 0 ? (
          // Composite STAGE: an explicit letterboxed box at the project aspect.
          // Overlays + captions position in normalized stage coords so PiP /
          // vertical-shorts geometry lands exactly in the live composite.
          <div
            key={stageScope}
            ref={stageRef}
            className="pv-stage"
            data-cut-stage data-cut-base-pending={waitingForBase && composedOnTop || undefined}
            data-cut-preview-source-ms={showVideo && video ? video.srcMs : undefined}
            data-cut-preview-frame-ms={frameMs}
            data-cut-preview-rate={rate}
            data-cut-preview-surface={playingStill ? 'playback-still' : exactOnScreen ? 'exact-frame' : liveComposedPlayback ? 'live-composite' : showVideo || holdingEnd ? 'live-source' : pendingEnd ? 'pending-frame' : composed ? 'exact-frame' : 'scrub-frame'}
            style={{ width: stageBox.w || undefined, height: stageBox.h || undefined }}
          >
            {showVideo ? (
              <>
                {/* Base track: on-screen element + the next clip parked behind it. */}
                <BaseVideoDeck
                  deck={deck}
                  pausedSource={(rate === 0 || rate === 1) && liveBaseVideo && !baseGrade && !hiddenLive.includes('color')
                    ? pausedSourceInfo(liveBaseVideo, project) : undefined}
                  pausedAtMs={rate === 0 ? liveBaseVideo?.srcMs : undefined}
                  onVisibleBaseKind={setVisibleBaseKind}
                  upcomingKey={playbackVideoKey(standby)}
                  onProxyReady={preparing ? (proxy, element) => onReady(proxy, element, livePlayheadMs()) : undefined}
                  frontRef={videoRef}
                  frameMs={frameMs}
                  // Base clip's color grade, CSS-approximated (exact = COMPOSED / final).
                  frontStyle={{ ...baseTransformStyle(video?.transform), ...(baseFilter ? { filter: baseFilter } : {}) }}
                  onSourceError={onSourceError}
                  decode={decodeReporter}
                />
                {/* Overlay video tracks above the base (PiP / B-roll / lower-thirds). */}
                {/* One keyed list: an overlay parked ahead of its start keeps
                    its element when it becomes active. */}
                {[...onlineOverlays.map((o) => ({ o, preroll: false })), ...upcomingOverlays.map((o) => ({ o, preroll: true }))].map(({ o, preroll }) => (
                  <OverlayVideo
                    key={o.clipId}
                    layer={o}
                    playheadMs={playheadMs} playbackRevision={`${seekRevision}:${headOpId}:${posterToolRevision}`}
                    composedOnTop={composedOnTop} rate={rate} livePlayheadMs={livePlayheadMs}
                    preroll={preroll}
                    decode={decodeReporter}
                    onLiveDrawn={onLiveDrawn}
                    onTitleCopyShown={onTitleCopyShown}
                    override={dragOverride?.clipId === o.clipId ? dragOverride.transform : null}
                  />
                ))}
                <PreviewOfflineOverlays entries={offlineOverlays}
                  relinkingAssetId={relinkingAssetId} onRelink={relinkAsset} onUseNew={acceptChangedAsset} />
                {/* Live caption text. */}
                {captions.map((c) => (
                  <CaptionText key={c.id} cap={c} projectHeight={projectHeight} />
                ))}
                <PendingBaseFrame key={`${seekRevision}:${headOpId}:${posterToolRevision}`} videoRef={videoRef} {...pending}
                  rate={rate} waiting={waitingForBase} decodeProblem={!!decodeProblem} canFreeRun={canFreeRun} frameMs={frameMs}
                  proxyStatus={!preparing ? undefined : proxyPriority && !decodeProblem ? 'switching' : 'pending'}
                  slot={deck.front === null || !eligible || baseGrade || overlays.length || captions.length || hiddenLive.length
                    ? null : deck.slots[deck.front]} />
              </>
            ) : offlineOverlays.length > 0 ? (
              <PreviewOfflineOverlays entries={offlineOverlays}
                relinkingAssetId={relinkingAssetId} onRelink={relinkAsset} onUseNew={acceptChangedAsset} />
            ) : null}
            <StagePoster src={posterSrc} seek={seekRevision} duration={durationMs} endSrc={endSrc} exact={exactOnScreen}
              waiting={waitingForBase && composedOnTop && !!onlineOverlays.length && !offlineAssetIds.size && !changedAssetIds.size}
              decodeBeforeLoad={holdingEnd || atEnd}
              alt={`frame at ${timecode(playheadMs)}`}
              className={rate === 0 && posterInFlight ? 'pv-stale' : ''}
              onLoad={() => { setPosterFailed(null); onPosterSettled() }}
              onError={onPosterError} onBusy={onPosterBusy}
            />
            {posterSrc && posterFailed ? <PreviewFrameError failure={posterFailed} /> : null}
            {(showVideo || keepOverlay) && (
              <ComposedFrameOverlay enabled={composedOnTop} largeOriginal={pending.largeOriginal} playheadMs={playheadMs} headOpId={headOpId}
                playCover={composed && playCoverEligible && onlineOverlays.some(o => canCoverTitleStartup(o, rate) && !titleCopies.has(o.clipId))}
                holdUntilLive={rate === 0 && !!liveBaseVideo && !visibleBaseKind}
                seekRevision={seekRevision} pendingEnd={keepOverlay}
                seekCover={!offlineAssetIds.size && !changedAssetIds.size && (onlineOverlays.length ? 'layers' : liveBaseVideo?.kind === 'proxy' && 'rewind')}
                durationMs={durationMs} frameMs={frameMs} toolRevision={posterToolRevision} onShownChange={setComposedShown} />
            )}
            {(rate === 1 || holdingEnd) && <div ref={endFrame} className="pv-base" aria-hidden="true"
              style={{ display: holdingEnd ? 'block' : 'none', zIndex: 'var(--z-clip)', background: 'var(--media-well)' }} />}
            {/* Framing guides: thirds and safe-area overlay — pure SVG,
                pointer-events none, tracks the letterboxed stage in %. Under the
                transform handles so interaction chrome stays on top. */}
            <GuideOverlay mode={guides} />
            {/* On-canvas transform handles for the selected, currently-visible
                overlay(s): drag the body to move, a corner to scale. Normalized
                state; commits edit.transform on pointer-up. Rendered in BOTH live
                and composed modes (the box tracks the stage either way). */}
            {handleOverlays.map((o) => (
              <TransformHandles
                key={o.clipId} clipId={o.clipId}
                locked={isTrackLocked(project?.tracks ?? [], o.trackId)}
                transform={dragOverride?.clipId === o.clipId ? dragOverride.transform : o.transform}
                stageRef={stageRef}
                pinResizePosition={o.keyedCamera}
                sourceAspect={o.sourceAspect}
                onCancel={() => setDragOverride(null)}
                onLive={(t) => setDragOverride({ clipId: o.clipId, transform: t })}
                onCommit={(t, resize) => void commitTransform(o.clipId,
                  dragTransform(o.storedTransform ?? o.transform, o.transform, t, !!o.keyedCamera, resize))}
              />
            ))}
            {/* #193b: draggable TITLE GHOST — drag the title to any spot on the actual
                frame while the Title drawer's "Place anywhere" mode is active. */}
            {titleGhost && (
              <div
                className="pv-title-ghost"
                data-cut-title-ghost
                style={{ left: `${titleGhost.x * 100}%`, top: `${titleGhost.y * 100}%`, textAlign: titleGhost.align }}
                onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); onTitleGhostDrag(e) }}
                onPointerMove={(e) => { if (e.buttons === 1) onTitleGhostDrag(e) }}
              >
                {titleGhost.text}
              </div>
            )}
            {/* Privacy DRAW-REGION capture layer — present only when the Inspector
                has armed draw mode. It overlays the whole frame, grabs pointer
                input (crosshair cursor), and renders the live drag box. On
                pointer-up it fires edit.redact with the normalized rect (handler
                above). pointer-events sit on THIS layer only when armed, so normal
                preview interaction is untouched the rest of the time. */}
            {redactArm && (
              <div
                className="pv-redact-capture"
                data-cut-redact-capture
                onPointerDown={onRedactDown}
                onPointerMove={onRedactMove}
                onPointerUp={onRedactUp}
              >
                {drawBox && (
                  <div
                    className="pv-redact-box"
                    data-cut-redact-box
                    style={{
                      left: `${Math.min(drawBox.x0, drawBox.x1) * 100}%`,
                      top: `${Math.min(drawBox.y0, drawBox.y1) * 100}%`,
                      width: `${Math.abs(drawBox.x1 - drawBox.x0) * 100}%`,
                      height: `${Math.abs(drawBox.y1 - drawBox.y0) * 100}%`,
                    }}
                  />
                )}
              </div>
            )}
            {/* Region-MASK draw overlay (Mask drawer, Q2) — draw + drag-resize a
                rect/ellipse/polygon over the frame; reports the verb-ready geometry
                back to the drawer (cut:mask-geometry). Keyed by clip+shape+nonce so a
                shape change / "Clear shape" gives a fresh draw. */}
            {maskArm && (
              <MaskOverlay
                key={`${maskArm.clip}-${maskArm.shape}-${maskArm.nonce}`}
                shape={maskArm.shape}
                stageRef={stageRef}
                onGeometry={(g: MaskGeometry) =>
                  document.dispatchEvent(new CustomEvent('cut:mask-geometry', { detail: g }))
                }
              />
            )}
          </div>
        ) : (
          <PreviewEmptyState
            hasProject={!!project}
            onImport={() => document.dispatchEvent(new CustomEvent('cut:open-import'))}
          />
        )}

        <PreviewMonitorOverlay
          project={project}
          playheadMs={playheadMs}
          revision={headOpId}
          onPause={() => setRate(0)}
          showVideo={showVideo}
          video={video}
          proxyBuilding={proxyBuilding}
          overlaysDropped={overlaysDropped}
          posterActive={!!posterSrc}
          showSpinner={showSpinner}
          posterChip={posterChip({
            project, playheadMs, durationMs, proxyBuilding, composed, failedSources, imageAssets, frameFailed: !!posterFailed,
            overlayCount: overlays.length, pendingEnd,
          })}
          livePreviewNotice={showVideo && !composedOnTop ? livePreviewNotice(hiddenLive, composed) : null}
        />

        {exact && (
          <PreviewExactReview
            exact={exact}
            exactNote={exactNote}
            saveBusy={saveBusy}
            onSave={() => void saveSection()}
            onExit={closeExactReview}
          />
        )}
        <PreviewContextMenu
          monitorRef={monitorRef}
          video={video}
          hasProject={!!project}
          playheadMs={playheadMs}
          onSeek={onSeek}
        />
      </div>

      <PreviewTransport
        playheadMs={playheadMs}
        durationMs={durationMs}
        fps={fps}
        timeMode={timeMode}
        rate={rate}
        playing={playing}
        snapNote={snapNote}
        snapBusy={snapBusy}
        hasProject={!!project}
        changedMedia={changedInEdit}
        exactBusy={exactBusy}
        hasSection={hasSection}
        audioOn={audioOn}
        mixBusy={mixBusy}
        mixPending={mixPending}
        mixProblem={mixProblem}
        meterAnalyser={meterAnalyser}
        composed={composed}
        video={video}
        onSeekTo={seekTo}
        onShuttle={shuttle}
        onPlayPause={playPause}
        onSnapFrame={() => void snapFrame()}
        onRenderSection={() => void renderSection()}
        onAudioToggle={() => setAudioOn((v) => !v)}
        onComposedToggle={() => setComposed((c) => !c)}
        guides={guides}
        onCycleGuides={cycleGuides}
        isFullscreen={isFullscreen}
        onFullscreenToggle={toggleFullscreen}
      />
    </section>
  )
}
