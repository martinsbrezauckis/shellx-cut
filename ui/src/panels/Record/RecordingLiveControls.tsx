import type { ReactNode } from 'react'
import { recordingPauseTransitionLabel, type RecordingPauseCapability, type RecordingPauseState } from './recordingPause'
import { Availability, type ControlAnswer } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { RecordingPauseControl } from './RecordingPauseControl'

interface RecordingLiveControlsProps {
  elapsed: string
  sceneName: string
  audioMeters: ReactNode
  captureSafety: ReactNode
  /** Explicit recovery controls appear directly below transport while a Stop retains ownership. */
  recoveryControls?: ReactNode
  pauseCapability: RecordingPauseCapability
  pauseEnabled: boolean
  pauseState: RecordingPauseState
  pauseMessage: string
  pauseAvailability?: ControlAnswer
  markerPending: boolean
  markerConfirmation?: string | null
  /** The capture remains owned after an unacknowledged Stop; the next Stop retries it. */
  stopRetry: boolean
  onMarker: () => void
  onPauseControl: () => void
  onStop: () => void
}

/**
 * The active transport owns marker, pause, and Stop. Camera and video-timer
 * controls remain in the right recording-settings rail.
 */
export function RecordingLiveControls({
  elapsed,
  sceneName,
  audioMeters,
  captureSafety,
  recoveryControls,
  pauseCapability,
  pauseEnabled,
  pauseState,
  pauseMessage,
  pauseAvailability,
  markerPending,
  markerConfirmation = null,
  stopRetry,
  onMarker,
  onPauseControl,
  onStop,
}: RecordingLiveControlsProps) {
  const paused = pauseState === 'paused'
  const transition = recordingPauseTransitionLabel(pauseState)
  return (
    <section className="rec-live-controls" data-cut-rec-live-controls aria-label="Live recording controls">
      <div className="rec-live-controls__transport">
        <div className="rec-live-controls__status">
          <div className={`rec-live-controls__state${paused || transition ? ' rec-live-controls__state--neutral' : ''}`} data-cut-rec-hud>
            {!transition && <span className={paused ? 'rec__hud-pause' : 'rec__hud-dot'} aria-hidden="true" />}
            <span>
              <strong data-cut-rec-elapsed>{elapsed}</strong>
              <small>{transition ?? (paused ? 'Paused' : 'Recording')} · {sceneName}</small>
            </span>
          </div>
          <span
            className="rec-live-controls__marker-feedback"
            data-cut-rec-marker-feedback={markerConfirmation ? true : undefined}
            role="status"
            aria-live="polite"
          >
            {markerConfirmation}
          </span>
        </div>
        <div className="rec-live-controls__actions" role="group" aria-label="Recording actions">
          <Button
            className="rec-live-controls__marker"
            data-cut-action="record-marker"
            busy={markerPending}
            onClick={onMarker}
          >
            {markerPending ? 'Saving marker…' : 'Flag marker (F12)'}
          </Button>
          <Button data-cut-action="record-stop" icon={<span aria-hidden="true">■</span>}
            data-cut-rec-stop-retry={stopRetry ? 'true' : undefined} onClick={onStop}>
            {stopRetry ? 'Retry Stop' : 'Stop'} (F9)
          </Button>
          {/* Pause and resume belongs to the person's option for this take: when it was not switched on,
              Pause cannot work in this take at all and is not drawn. */}
          {pauseEnabled && (
            <Availability rule="record.pause">
              <RecordingPauseControl
                mode="live"
                capability={pauseCapability}
                enabled={pauseEnabled}
                state={pauseState}
                message={pauseMessage}
                availability={pauseAvailability}
                onEnabled={() => undefined}
                onControl={onPauseControl}
              />
            </Availability>
          )}
        </div>
      </div>
      {recoveryControls && <div className="rec-live-controls__recovery">{recoveryControls}</div>}
      {captureSafety && <div className="rec-live-controls__safety">{captureSafety}</div>}
      {audioMeters && <div className="rec-live-controls__meters" data-cut-rec-live-audio-meters>{audioMeters}</div>}
    </section>
  )
}
