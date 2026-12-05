import {
  STUDIO_BACKGROUND_PRESETS,
  studioBackgroundPreset,
  type StudioBackground,
  type StudioCameraPosition,
  type StudioCameraShape,
  type StudioState,
} from './studioTypes'
import type { ReactNode } from 'react'
import { CameraControl, type CameraCapability } from './CameraControl'
import { RecordingSettingsTabs, type RecordingSettingsSection } from './RecordingSettingsTabs'
import { Availability, useControl } from '../../lib/availability'
import { Select } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { liveLockConditions } from './recordLock'
import type { CameraRead } from './recordingSettingsProps'
import type { RecordLock } from './recordLock'
import './cameraControl.css'
import './recordingSettingsTabs.css'

interface StudioControlsProps {
  cameraSeparate?: boolean
  cameraPresentationFixed?: boolean
  onCameraSeparate?: (separate: boolean) => void
  videoTimerControl: ReactNode
  captureTimingControl: ReactNode
  videoQualityControl: ReactNode
  studio: StudioState
  onBackground: (background: StudioBackground) => void
  cameraCapability: CameraCapability
  cameraDeviceId: string | null
  configurationDisabled: boolean
  liveAdjustDisabled: boolean
  rawCapture: boolean
  /** Why the settings cannot change now (one value for the page); forwarded to the settings pages once they take it. */
  lock?: RecordLock | null
  cameraLock?: RecordLock | null
  /** What the capture check knows about cameras: still checking, read, or failed. */
  cameraRead?: CameraRead
  /** Pause and resume is switched on for the next take. */
  pauseOn?: boolean
  /** The next steps a reason line may offer; absent: the sentence shows without the step. */
  onRefreshSources?: () => void
  onTurnOffPause?: () => void
  onChoosePolished?: () => void
  onStopRecording?: () => void
  onCancelCountdown?: () => void
  onCameraEnabled: (enabled: boolean) => void
  onCameraDevice: (deviceId: string) => void
  onCameraPosition: (position: StudioCameraPosition) => void
  onCameraShape: (shape: StudioCameraShape) => void
  onCameraSize: (size: number) => void
  onCameraReset: () => void
}

export function StudioControls({
  cameraSeparate,
  cameraPresentationFixed,
  onCameraSeparate,
  videoTimerControl,
  captureTimingControl,
  videoQualityControl,
  studio,
  onBackground,
  cameraCapability,
  cameraDeviceId,
  configurationDisabled,
  liveAdjustDisabled,
  lock,
  cameraLock,
  cameraRead,
  pauseOn,
  onRefreshSources,
  onTurnOffPause,
  onChoosePolished,
  onStopRecording,
  rawCapture,
  onCameraEnabled,
  onCameraDevice,
  onCameraPosition,
  onCameraShape,
  onCameraSize,
  onCameraReset,
}: StudioControlsProps) {
  const backgroundAnswer = useControl('studio-background-select', liveLockConditions(lock, lock === undefined && liveAdjustDisabled))
  const pages: Record<RecordingSettingsSection, ReactNode> = {
    camera: (
      <CameraControl
        cameraSeparate={cameraSeparate}
        cameraPresentationFixed={cameraPresentationFixed}
        onCameraSeparate={onCameraSeparate}
        capability={cameraCapability}
        enabled={studio.camera.enabled}
        deviceId={cameraDeviceId}
        disabled={configurationDisabled}
        lock={cameraLock === undefined ? lock : cameraLock}
        cameraRead={cameraRead}
        pauseOn={pauseOn}
        onRefreshSources={onRefreshSources}
        onStopRecording={onStopRecording}
        onChoosePolished={onChoosePolished}
        onTurnOffPause={onTurnOffPause}
        rawCapture={rawCapture}
        onEnabled={onCameraEnabled}
        onDevice={onCameraDevice}
        layout={studio.camera}
        liveAdjustDisabled={liveAdjustDisabled}
        onPosition={onCameraPosition}
        onShape={onCameraShape}
        onSize={onCameraSize}
        onReset={onCameraReset}
      />
    ),
    background: (
      <div className="rec-studio-controls__group" data-cut-studio-background={studio.background} data-cut-studio-preset={studio.background}>
        <span className="rec-studio-controls__label" id="rec-background-label">Behind the recording</span>
        <Select
          className="rec-studio-controls__select"
          data-cut-action="studio-background-select"
          data-cut-studio-background-select
          aria-labelledby="rec-background-label"
          value={studio.background}
          availability={backgroundAnswer}
          options={STUDIO_BACKGROUND_PRESETS.map((preset) => ({ value: preset.id, label: preset.label }))}
          onChange={(value) => onBackground(value as StudioBackground)}
        />
        <small data-cut-studio-background-description>{studioBackgroundPreset(studio.background).description}</small>
      </div>
    ),
    timer: (
      <>
        <Notice tone="neutral" live="off" className="rec-settings-tabs__note">The on-video timer appears in the finished video. It does not stop capture<Availability rule="record.pause"> or control capture Pause</Availability>.</Notice>
        {videoTimerControl}
      </>
    ),
    timing: captureTimingControl,
    quality: videoQualityControl,
  }

  return (
    <aside className="rec-studio-controls" aria-label="Recording settings">
      <div className="rec-studio-controls__head">
        <div>
          <h2>3 · Recording settings</h2>
        </div>
      </div>
      <Notice tone="neutral" live="off" className="rec-settings-tabs__note">Choose a setting. Its controls appear below.</Notice>
      <RecordingSettingsTabs pages={pages} />
    </aside>
  )
}
