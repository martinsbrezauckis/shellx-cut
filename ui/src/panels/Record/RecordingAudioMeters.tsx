import { recordingNotice } from './recordingUiModel'
import type { ScreenRecordStatusResult } from '../../lib/clientResults'
import { recordingAudioMeterPresentation, type RecordingAudioMeterPresentation } from './recordingAudioMeterPresentation'
import { Meter, Notice } from '../../ds/feedback'
import './recordingAudioMeters.css'

interface RecordingAudioMetersProps {
  meters: ScreenRecordStatusResult['audio_meters'] | null
  statusError?: string | null
}

function AudioMeterRow({ meter }: { meter: RecordingAudioMeterPresentation }) {
  const compact = meter.state === 'not_requested' || meter.state === 'unavailable'
  if (compact) {
    return (
      <div
        className="rec-audio-meter rec-audio-meter--compact"
        data-cut-rec-audio-meter={meter.label.toLowerCase()}
        data-cut-rec-audio-meter-state={meter.state}
      >
        <div className="rec-audio-meter__heading">
          <strong>{meter.label}</strong>
          <span>{meter.state.replaceAll('_', ' ')}</span>
        </div>
        <small role="status" data-cut-rec-audio-meter-detail>{meter.detail}</small>
      </div>
    )
  }
  return (
    <div className="rec-audio-meter" data-cut-rec-audio-meter={meter.label.toLowerCase()} data-cut-rec-audio-meter-state={meter.state}>
      <div className="rec-audio-meter__heading">
        <strong>{meter.label}</strong>
        <span data-cut-rec-audio-meter-state>{meter.levelText ?? meter.state.replaceAll('_', ' ')}</span>
      </div>
      {/* The input is a percent of -60..0 dBFS on the wire; the shared Meter takes dBFS, so the reading goes in as it is. */}
      <Meter
        orientation="horizontal"
        size="sm"
        label={`${meter.label} level`}
        level={meter.levelDbfs ?? -Infinity}
        clipped={meter.clipping}
        valueText={meter.levelText ?? meter.detail}
        data-cut-rec-audio-meter-level
      />
      <small role="status" data-cut-rec-audio-meter-detail>{meter.detail}</small>
      {meter.clipping && <small data-cut-rec-audio-meter-clipping>Clipping</small>}
    </div>
  )
}

/**
 * Receives only the active-capture status projection. The parent owns whether
 * it is mounted; this component never opens or tests an audio input itself.
 */
export function RecordingAudioMeters({ meters, statusError = null }: RecordingAudioMetersProps) {
  if (!meters && !statusError) return null
  return (
    <section className="rec-audio-meters" data-cut-rec-audio-meters aria-label="Recording audio levels">
      {statusError && (
        <Notice tone="error" form="compact" className="rec-audio-meters__error" data-cut-rec-audio-meter-status-error>
          {recordingNotice(statusError, 'Sound levels could not be checked. Check the audio source and try again.')}
        </Notice>
      )}
      {meters && <>
        <AudioMeterRow meter={recordingAudioMeterPresentation('Microphone', meters.microphone)} />
        <AudioMeterRow meter={recordingAudioMeterPresentation('System audio', meters.system_audio)} />
      </>}
    </section>
  )
}
