import { Availability, availabilitySentence, useAvailability, useControl } from '../../lib/availability'
import type { GreyConditions } from '../../lib/availability/types'
import { Button } from '../../ds/controls'
import { useRef, useState, type KeyboardEvent, type MouseEvent } from 'react'
import { isMockRuntime } from '../../mockBootstrap'
import { CHECKING_RECORDING_LINE, UNKNOWN_RECORDING_LINE, recordingPauseTransitionLabel, type RecordingPauseState } from './recordingPause'
import { recordingNotice } from './recordingUiModel'
import { studioBackgroundPreset, type StudioState } from './studioTypes'
import type { RecordingSourcePreviewPresentation } from './recordingNativeSourcePreview'
import { recordingLivePreviewWords } from './recordingLiveFramePresentation'
import { useRecordingLiveFrame } from './useRecordingLiveFrame'
import { MediaImage } from '../../lib/MediaImage'
import { RecordingCompositionMenu, type RecordingCompositionActions, type RecordingCompositionMenuState } from './RecordingCompositionMenu'
import { RecordingPortalCroppedPreview, type RecordingPortalCrop } from './RecordingPortalCroppedPreview'
import './recordingSourcePreview.css'
import './recordingCompositionMenu.css'

interface StudioPreviewProps {
  studio: StudioState
  phase: 'idle' | 'countdown' | 'starting' | 'recording' | 'finalizing' | 'done' | 'error'
  elapsed: string
  sceneName: string
  sceneState: string
  sourcePreview: RecordingSourcePreviewPresentation
  /** What holds Preview source now (no source chosen, the take is starting); the first true one decides. */
  sourcePreviewConditions?: GreyConditions
  /** The preview is starting: Preview source shows its own work. */
  sourcePreviewBusy?: boolean
  onSourcePreviewStart?: () => void
  activeCaptureId?: string | null
  pauseState: RecordingPauseState
  cameraOnly: boolean
  microphoneRecording: boolean
  regionSize?: { width: number; height: number } | null
  portalCrop?: RecordingPortalCrop | null
  actions?: RecordingCompositionActions
}

export function StudioPreview({ studio, phase, elapsed, sceneName, sceneState, sourcePreview, sourcePreviewConditions, sourcePreviewBusy = false, onSourcePreviewStart, activeCaptureId, pauseState, cameraOnly, microphoneRecording, regionSize = null, portalCrop = null, actions }: StudioPreviewProps) {
  const previewAvailability = useAvailability('record.source-preview')
  const previewStartAnswer = useControl('record-source-preview', sourcePreviewConditions)
  const [menu, setMenu] = useState<RecordingCompositionMenuState | null>(null)
  const triggerRef = useRef<HTMLElement | null>(null)
  const previewRef = useRef<HTMLDivElement | null>(null)
  const rawCapture = actions?.rawCapture ?? false
  const openMenu = (event: MouseEvent<HTMLElement> | KeyboardEvent<HTMLElement>, target: RecordingCompositionMenuState['target']) => {
    if (!actions) return
    event.preventDefault()
    event.stopPropagation()
    triggerRef.current = event.currentTarget
    const rect = event.currentTarget.getBoundingClientRect()
    const pointer = 'clientX' in event && event.type === 'contextmenu'
    setMenu({ x: pointer ? event.clientX : rect.left + 12, y: pointer ? event.clientY : rect.top + 28, target })
  }
  const menuKey = (event: KeyboardEvent<HTMLElement>, target: RecordingCompositionMenuState['target']) => {
    if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) openMenu(event, target)
  }
  const closeMenu = () => {
    setMenu(null)
    requestAnimationFrame(() => {
      const target = triggerRef.current?.isConnected ? triggerRef.current : previewRef.current
      target?.focus({ preventScroll: true })
    })
  }
  const preset = studioBackgroundPreset(studio.background)
  const offlineFixture = typeof window !== 'undefined' && isMockRuntime()
  const liveCaptureId = phase === 'recording' && activeCaptureId ? activeCaptureId : null
  const live = useRecordingLiveFrame(liveCaptureId)
  const showLive = phase === 'recording'
  const paused = pauseState === 'paused'
  const transition = showLive ? recordingPauseTransitionLabel(pauseState) : undefined
  const showSource = phase === 'idle' || phase === 'countdown'
  // The recorder can still return a ready frame from the ended screen.
  const showLiveFrame = showLive && !cameraOnly && !paused && !transition && live?.state === 'ready'
  const frameUrl = showLiveFrame ? live.frameUrl : showSource ? sourcePreview.frameUrl : null
  const showSourcePreviewAction = showSource && !frameUrl
    && !['starting', 'ready', 'paused'].includes(sourcePreview.state)
  const liveWords = transition ? {
    heading: 'Recording source',
    headingNote: '',
    label: transition,
    detail: pauseState === 'unknown' ? UNKNOWN_RECORDING_LINE : CHECKING_RECORDING_LINE,
  } : recordingLivePreviewWords({
    presentation: live, hasCapture: liveCaptureId !== null, hasFrame: frameUrl !== null, paused, cameraOnly, microphoneRecording,
  })
  const sourceLabel = showLive ? liveWords.label
    : frameUrl ? offlineFixture ? 'Offline fixture · not captured' : 'Selected source · before recording'
      : sourcePreview.state === 'idle' || sourcePreview.state === 'stopped' ? 'Source preview is off' : 'No source frame'
  const unavailableDetail = showLive
    ? liveWords.detail
    : showSource && previewAvailability.state === 'absent' ? availabilitySentence('record.source-preview')
    : showSource ? sourcePreview.state === 'idle' || sourcePreview.state === 'stopped'
      ? 'Click Preview source to see real pixels from the selected display or window.' : sourcePreview.detail
      : phase === 'starting' ? 'Waiting for recording to start.'
      : phase === 'finalizing' ? 'Recording has stopped. Finishing the file.'
        : 'The recording is no longer live. Select a source to preview again.'
  return (
    <div className="rec-studio-preview__frame">
      <div className="rec-studio-preview__chrome">
        <div className="rec-studio-preview__heading">
          <span>{showLive ? liveWords.heading : '2 · Selected source'}</span>
          <small>{showLive ? liveWords.headingNote : 'Preview starts only when you ask'}</small>
        </div>
      </div>
      <div
        ref={previewRef}
        className={`rec-studio-preview rec-studio-preview--${rawCapture ? 'none' : studio.background}`}
        role="group"
        tabIndex={actions ? 0 : undefined}
        aria-haspopup={actions ? 'menu' : undefined}
        aria-expanded={actions ? menu?.target === 'composition' : undefined}
        onContextMenu={(event) => openMenu(event, 'composition')}
        onKeyDown={(event) => menuKey(event, 'composition')}
        data-cut-studio-preview
        data-cut-action="record-composition-context-menu"
        data-cut-studio-background={studio.background}
        data-cut-studio-preset={preset.id}
        data-cut-studio-camera-enabled={studio.camera.enabled && !rawCapture ? 'true' : 'false'}
        aria-label={showLive ? 'Live recording source preview' : rawCapture ? 'Raw source preview' : `Studio preview: ${preset.description}`}
      >
        <div
          className="rec-studio-preview__screen"
          data-cut-rec-native-preview-state={showLive ? live?.state ?? 'connecting' : showSource ? sourcePreview.state : 'idle'}
          data-cut-rec-native-preview-kind={frameUrl ? showLive ? 'recording' : offlineFixture ? 'fixture' : 'source' : 'unavailable'}
          data-cut-rec-live-capture-id={liveCaptureId ?? undefined}
        >
          {frameUrl ? portalCrop && !showLive ? <RecordingPortalCroppedPreview crop={portalCrop} /> : (
            <MediaImage
              className="rec-studio-preview__native-frame"
              style={regionSize ? { objectFit: 'contain' } : undefined}
              data-cut-rec-native-preview-frame
              src={frameUrl}
              alt={showLive ? 'Current frame from this recording' : offlineFixture ? 'Offline source preview fixture, not desktop capture' : 'Selected source preview before recording'}
            />
          ) : (
            <div className="rec-studio-preview__empty" data-cut-rec-preview-unavailable>
              <strong>{sourceLabel}</strong>
              <span>{recordingNotice(unavailableDetail, 'The preview is unavailable. Check your recording source and try again.')}</span>
              {showSourcePreviewAction && onSourcePreviewStart && (
                <Availability rule="record.source-preview">
                <Button variant="secondary" className="rec-studio-preview__source-action"
                  data-cut-action="record-source-preview" availability={previewStartAnswer} reasonPlace="tooltip"
                  busy={sourcePreviewBusy} onClick={onSourcePreviewStart}>Preview source</Button>
                </Availability>
              )}
            </div>
          )}
          {frameUrl && <span className="rec-studio-preview__screen-label">{sourceLabel}{regionSize ? ` · ${regionSize.width} × ${regionSize.height}` : ''}</span>}
        </div>
        {studio.camera.enabled && !rawCapture && (
          <div
            className={`rec-studio-preview__camera rec-studio-preview__camera--${studio.camera.shape}`}
            data-cut-rec-camera-layout-preview
            data-cut-action="record-camera-menu"
            role={actions ? 'button' : undefined}
            tabIndex={actions ? 0 : undefined}
            aria-haspopup={actions ? 'menu' : undefined}
            aria-expanded={actions ? menu?.target === 'camera' : undefined}
            aria-label="Camera layout preview actions"
            onClick={(event) => openMenu(event, 'camera')}
            onContextMenu={(event) => openMenu(event, 'camera')}
            onKeyDown={(event) => {
              if (event.key === 'Enter' || event.key === ' ') openMenu(event, 'camera')
              else menuKey(event, 'camera')
            }}
            style={{
              left: `${studio.camera.x * 100}%`,
              top: `${studio.camera.y * 100}%`,
              width: `${studio.camera.size * 56.25}%`,
              height: `${studio.camera.size * 100}%`,
            }}
          >
            Camera
          </div>
        )}
        <div className="rec-studio-preview__status" data-cut-rec-preview-status role="status" aria-live="polite">
          <span data-cut-rec-preview-phase={phase}
            data-cut-rec-preview-paused={paused && phase === 'recording' ? 'true' : undefined}
            data-cut-rec-preview-unconfirmed={transition ? 'true' : undefined}>
            {phase === 'recording' ? transition ?? (paused ? 'Paused' : 'REC') : phase === 'countdown' || phase === 'starting' ? 'Starting'
              : phase === 'finalizing' ? 'Finishing' : phase === 'error' ? 'Needs attention' : phase === 'done' ? 'Recorded' : 'Ready'}
          </span>
          <span data-cut-rec-scene-preview={sceneState}>{sceneName}</span>
          <span>{elapsed}</span>
        </div>
      </div>
      {menu && actions && <RecordingCompositionMenu menu={menu} studio={studio} actions={actions} onClose={closeMenu} />}
    </div>
  )
}
