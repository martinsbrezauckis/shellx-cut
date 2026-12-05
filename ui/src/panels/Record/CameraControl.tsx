import { useState } from 'react'
import { Availability, AvailabilityGroup, availabilitySentence, useControl } from '../../lib/availability'
import { openPermissionSettings } from '../../lib/tauri'
import type { GreyConditions } from '../../lib/availability'
import { Button, Segmented, Switch } from '../../ds/controls'
import { Select, Slider } from '../../ds/inputs'
import { Loading, Notice } from '../../ds/feedback'
import { recordingNotice } from './recordingUiModel'
import { configLockConditions, liveLockConditions, type RecordLock } from './recordLock'
import {
  cameraPositionLabel, STUDIO_POSITION_GRID,
  type StudioCameraPosition, type StudioCameraShape, type StudioCameraState,
} from './studioTypes'

export type CameraDeviceState =
  | 'ready'
  | 'permission_required'
  | 'permission_denied'
  | 'busy'
  | 'no_frame'
  | 'missing'
  | 'enumerated'

export interface CameraDeviceInfo {
  id: string
  label: string
  state: CameraDeviceState
  detail: string
  action?: 'open_privacy_settings'
}

export interface CameraCapability {
  supported: boolean
  devices: CameraDeviceInfo[]
  detail: string
}

interface CameraControlProps {
  /** Why the settings cannot change now (from the page, `recordLockOf`). Without it `disabled` and `liveAdjustDisabled` keep today's one flag. */
  lock?: RecordLock | null
  /** `checking` while the first look for cameras runs, `failed` when it failed; without it the camera list is taken as read. */
  cameraRead?: 'checking' | 'read' | 'failed'
  /** Pause and resume is on for the next recording: it takes the camera away. */
  pauseOn?: boolean
  onRefreshSources?: () => void
  onStopRecording?: () => void
  onChoosePolished?: () => void
  onTurnOffPause?: () => void
  cameraSeparate?: boolean
  cameraPresentationFixed?: boolean
  onCameraSeparate?: (separate: boolean) => void
  capability: CameraCapability
  enabled: boolean
  deviceId: string | null
  disabled?: boolean
  rawCapture?: boolean
  onEnabled: (enabled: boolean) => void
  onDevice: (deviceId: string) => void
  layout: StudioCameraState
  liveAdjustDisabled?: boolean
  onPosition: (position: StudioCameraPosition) => void
  onShape: (shape: StudioCameraShape) => void
  onSize: (size: number) => void
  onReset: () => void
}

export const NO_CAMERA_CAPABILITY: CameraCapability = {
  supported: false,
  devices: [],
  detail: 'Camera recording is unavailable in this build.',
}

export function cameraSelectionError(
  capability: CameraCapability,
  enabled: boolean,
  deviceId: string | null,
  rawCapture: boolean,
): string | null {
  if (!enabled || rawCapture) return null
  if (!capability.supported) return recordingNotice(capability.detail, 'Camera recording is unavailable with this setup.')
  const selected = capability.devices.find((device) => device.id === deviceId)
  if (!selected) return 'Choose an available camera before recording.'
  if (selected.state === 'ready' || selected.state === 'permission_required') return null
  return recordingNotice(selected.detail || `${selected.label} is not ready for recording.`, 'The camera is unavailable. Check its connection and system permissions.')
}

const POSITION_GLYPH: Record<StudioCameraPosition, string> = { top_left: '↖', top_right: '↗', bottom_right: '↘', bottom_left: '↙' }
const SHAPES = [['circle', 'Circle'], ['rounded_rect', 'Rounded rectangle']] as const

interface BodyProps {
  onStopRecording?: () => void
  showReadiness: boolean
  config: GreyConditions
  live: GreyConditions
  capability: CameraCapability
  enabled: boolean
  deviceId: string | null
  cameraSeparate: boolean
  cameraPresentationFixed: boolean
  layout: StudioCameraState
  onEnabled: (enabled: boolean) => void
  onCameraSeparate?: (separate: boolean) => void
  onDevice: (deviceId: string) => void
  onPosition: (position: StudioCameraPosition) => void
  onShape: (shape: StudioCameraShape) => void
  onSize: (size: number) => void
  onReset: () => void
}

/** Drawn only when the tab shows its controls, so a replaced tab holds no answer in the registry. */
function CameraBody({ onStopRecording, showReadiness, config, live, capability, enabled, deviceId, cameraSeparate, cameraPresentationFixed, layout, onEnabled, onCameraSeparate, onDevice, onPosition, onShape, onSize, onReset }: BodyProps) {
  const selected = capability.devices.find((device) => device.id === deviceId)
  const state = selected?.state ?? (capability.devices.length ? 'missing' : 'unavailable')
  return (
    <div
      className="rec-studio-controls__camera"
      data-cut-studio-camera-status={state}
      data-cut-studio-camera-available={capability.supported ? 'true' : 'false'}
      data-cut-rec-camera-enabled={enabled ? 'true' : 'false'}
    >
      <AvailabilityGroup id="record-camera-config" blocked="grey" conditions={config} onNext={onStopRecording} linePlace="end">
        <CameraSwitch config={config} enabled={enabled} onEnabled={onEnabled} />
        {(enabled || cameraPresentationFixed) && <CameraOptions showReadiness={showReadiness} config={config} capability={capability} deviceId={deviceId} cameraSeparate={cameraSeparate} cameraPresentationFixed={cameraPresentationFixed} state={state} onCameraSeparate={onCameraSeparate} onDevice={onDevice} />}
      </AvailabilityGroup>
      {enabled && (
        <AvailabilityGroup id="record-camera-layout" blocked="grey" conditions={live} linePlace="end">
          <CameraLayout live={live} layout={layout} onPosition={onPosition} onShape={onShape} onSize={onSize} onReset={onReset} />
        </AvailabilityGroup>
      )}
    </div>
  )
}

/** The camera switch: its answer is read inside its group, so a greyed group greys it. */
function CameraSwitch({ config, enabled, onEnabled }: { config: GreyConditions; enabled: boolean; onEnabled: (enabled: boolean) => void }) {
  const toggle = useControl('record-camera-toggle', config)
  return (
    <Switch
      label="Camera"
      hint="Include a camera take"
      data-cut-rec-camera-toggle
      data-cut-action="record-camera-toggle"
      checked={enabled}
      availability={toggle}
      onChange={(event) => onEnabled(event.target.checked)}
    />
  )
}

/** "Edit later" and the source list: drawn only while the camera is on. */
function CameraOptions({ showReadiness, config, capability, deviceId, cameraSeparate, cameraPresentationFixed, state, onCameraSeparate, onDevice }: {
  showReadiness: boolean
  config: GreyConditions
  capability: CameraCapability
  deviceId: string | null
  cameraSeparate: boolean
  cameraPresentationFixed: boolean
  state: string
  onCameraSeparate?: (separate: boolean) => void
  onDevice: (deviceId: string) => void
}) {
  const selected = capability.devices.find((device) => device.id === deviceId)
  const separate = useControl('rec-camera-separate', { 'record.camera-presentation-fixed': cameraPresentationFixed, ...config })
  const device = useControl('rec-camera-device', config)
  const [privacyLine, setPrivacyLine] = useState<string | null>(null)
  const openPrivacy = async () => {
    const reply = await openPermissionSettings('camera')
    setPrivacyLine(reply.status === 'opened'
      ? 'The privacy settings are open. Allow ShellX Cut to use the camera, then check again.'
      : `${reply.cause} ${reply.suggested_action}`)
  }
  return (
    <>
      <Switch
        label="Edit the camera later (own track)"
        hint={cameraSeparate
          ? 'The camera gets its own Camera track in Edit; you can move, resize, cut or hide it.'
          : 'The camera is drawn into the video as recorded.'}
        data-cut-action="rec-camera-separate"
        data-cut-rec-camera-separate
        checked={cameraSeparate}
        availability={separate}
        onChange={(event) => onCameraSeparate?.(event.target.checked)}
      />
      <div className="rec-studio-controls__group">
        <Select
          label="Camera source"
          size="sm"
          placeholder="Choose camera"
          value={selected ? deviceId : ''}
          options={capability.devices.map((item) => ({ value: item.id, label: item.label }))}
          availability={device}
          data-cut-action="rec-camera-device"
          data-cut-rec-camera-device
          onChange={(value) => onDevice(value)}
        />
        {showReadiness && (
          <>
            <small data-cut-rec-camera-state={state}>{recordingNotice(selected?.detail ?? 'Choose an available camera source.', 'The camera is unavailable. Check its connection and system permissions.')}</small>
            {selected?.action === 'open_privacy_settings' && (
              <>
                <Button size="sm" data-cut-action="record-camera-privacy-settings" data-cut-rec-permission-settings="camera" onClick={() => void openPrivacy()}>Open privacy settings</Button>
                {privacyLine && <small role="status" data-cut-rec-permission-settings-result="camera">{privacyLine}</small>}
              </>
            )}
          </>
        )}
      </div>
    </>
  )
}

/** Where the camera sits and how big: drawn only while the camera is on. */
function CameraLayout({ live, layout, onPosition, onShape, onSize, onReset }: {
  live: GreyConditions
  layout: StudioCameraState
  onPosition: (position: StudioCameraPosition) => void
  onShape: (shape: StudioCameraShape) => void
  onSize: (size: number) => void
  onReset: () => void
}) {
  const position = useControl('record-camera-position', live)
  const shape = useControl('record-camera-shape', live)
  const size = useControl('rec-camera-size', live)
  const reset = useControl('record-camera-layout-reset', live)
  const sizePercent = Math.round(layout.size * 100)
  return (
    <div className="rec-camera-layout" data-cut-rec-camera-layout data-cut-rec-camera-layout-disabled={position.state !== 'ready' ? 'true' : 'false'}>
      <span className="rec-studio-controls__label">Camera position</span>
      <Segmented
        label="Camera position"
        mode="toggle"
        variant="wrap"
        size="sm"
        className="rec-camera-layout__corners"
        value={layout.position}
        onChange={(value) => onPosition(value as StudioCameraPosition)}
        options={STUDIO_POSITION_GRID.map((corner) => ({
          value: corner,
          label: `${POSITION_GLYPH[corner]} ${cameraPositionLabel(corner)}`,
          tooltip: `Move camera to ${cameraPositionLabel(corner).toLowerCase()}`,
          availability: position,
          props: { 'data-cut-action': 'record-camera-position', 'data-cut-rec-camera-position': corner },
        }))}
      />
      <Button
        size="sm"
        className="rec-camera-layout__reset"
        data-cut-action="record-camera-layout-reset"
        tooltip="Restore this scene’s camera layout"
        availability={reset}
        onClick={onReset}
      >Reset camera layout</Button>
      <span className="rec-studio-controls__label">Camera shape</span>
      <Segmented
        label="Camera shape"
        mode="toggle"
        variant="wrap"
        size="sm"
        value={layout.shape}
        onChange={(value) => onShape(value as StudioCameraShape)}
        options={SHAPES.map(([value, label]) => ({
          value,
          label,
          tooltip: `Set camera shape to ${value === 'circle' ? 'circle' : 'rounded rectangle'}`,
          availability: shape,
          props: { 'data-cut-action': 'record-camera-shape', 'data-cut-rec-camera-shape': value },
        }))}
      />
      <div className="rec-camera-layout__size">
        <span className="rec-studio-controls__label">Camera size <output data-cut-rec-camera-size-value>{sizePercent}%</output></span>
        <Slider
          aria-label="Camera size"
          data-cut-action="rec-camera-size"
          data-cut-rec-camera-size
          min={12}
          max={50}
          step={1}
          value={sizePercent}
          availability={size}
          formatValue={(value) => `${value}%`}
          onChange={(value) => onSize(value / 100)}
        />
      </div>
    </div>
  )
}

export function CameraControl({
  lock, cameraRead = 'read', pauseOn = false, onRefreshSources, onStopRecording, onChoosePolished, onTurnOffPause,
  cameraSeparate = true,
  cameraPresentationFixed = false,
  onCameraSeparate,
  capability,
  enabled,
  deviceId,
  disabled = false,
  rawCapture = false,
  onEnabled,
  onDevice,
  layout,
  liveAdjustDisabled = false,
  onPosition,
  onShape,
  onSize,
  onReset,
}: CameraControlProps) {
  const noCamera = !cameraPresentationFixed && cameraRead !== 'checking' && (!capability.supported || capability.devices.length === 0)
  const controls = cameraRead === 'checking' && !cameraPresentationFixed ? <Loading label="Looking for cameras" /> : (
    <AvailabilityGroup id="record-camera-none" blocked="replace" conditions={{ 'record.camera-none': noCamera }} onNext={onRefreshSources}>
    {/* After the screen has ended, the live take owns the camera presentation. The next take's setup may be different. */}
    <AvailabilityGroup id="record-camera-mode" blocked="replace" conditions={{ 'record.pause-on': pauseOn && !cameraPresentationFixed, 'record.raw-mode': rawCapture && !cameraPresentationFixed }} onNext={pauseOn ? onTurnOffPause : onChoosePolished}>
      <CameraBody
        config={configLockConditions(lock, disabled)}
        live={liveLockConditions(lock, liveAdjustDisabled)}
        onStopRecording={lock === 'recording' ? onStopRecording : undefined}
        showReadiness={lock !== 'recording' && lock !== 'checking' && lock !== 'unknown'}
        capability={capability} enabled={enabled} deviceId={deviceId} cameraSeparate={cameraSeparate} cameraPresentationFixed={cameraPresentationFixed} layout={layout}
        onEnabled={onEnabled} onCameraSeparate={onCameraSeparate} onDevice={onDevice}
        onPosition={onPosition} onShape={onShape} onSize={onSize} onReset={onReset}
      />
    </AvailabilityGroup>
    </AvailabilityGroup>
  )
  return cameraPresentationFixed ? controls : (
    <Availability rule="record.camera" replacement={<Notice tone="neutral" className="rec-settings-tabs__note">{availabilitySentence('record.camera')}</Notice>}>
      {controls}
    </Availability>
  )
}
