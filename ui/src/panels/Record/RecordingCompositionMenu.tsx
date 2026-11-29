import { useAvailability, useControl } from '../../lib/availability'
import { ContextMenu } from '../../ds/overlays'
import { toast } from '../../ds/feedback'
import type { CameraCapability } from './CameraControl'
import { configLockConditions, liveLockConditions, type RecordLock } from './recordLock'
import {
  studioBackgroundPreset, cameraPositionLabel,
  type StudioState, type StudioBackground, type StudioCameraPosition, type StudioCameraShape,
} from './studioTypes'

export interface RecordingCompositionActions {
  cameraCapability: CameraCapability
  cameraDeviceId: string | null
  rawCapture: boolean
  /** Why the settings cannot change now; without it the two flags below keep today's one reason. */
  lock?: RecordLock | null
  /** Pause and resume is on for the next recording: it takes the camera away. */
  pauseOn?: boolean
  configurationDisabled?: boolean
  liveAdjustDisabled?: boolean
  onCameraEnabled(enabled: boolean): void
  onCameraPosition(position: StudioCameraPosition): void
  onCameraShape(shape: StudioCameraShape): void
  onCameraReset(): void
  onBackground(background: StudioBackground): void
}

export interface RecordingCompositionMenuState {
  x: number
  y: number
  target: 'composition' | 'camera'
}

/** Alternative access to the same guarded composition controls, never a
 * separate scene or capture mutation path. A context menu is built FOR its
 * thing (GREYING.md): the camera menu opens on the camera picture only, and
 * a menu whose every item waits for one reason is not drawn; the shared
 * context menu says that reason once instead. */
export function RecordingCompositionMenu({ menu, studio, actions, onClose }: {
  menu: RecordingCompositionMenuState
  studio: StudioState
  actions: RecordingCompositionActions
  onClose(): void
}) {
  const cameraFact = useAvailability('record.camera')
  const config = configLockConditions(actions.lock, actions.configurationDisabled ?? false)
  const live = liveLockConditions(actions.lock, actions.liveAdjustDisabled ?? false)
  const noCamera = !studio.camera.enabled && (!actions.cameraCapability.supported || actions.cameraCapability.devices.length === 0)
  const cameraVisible = studio.camera.enabled && !actions.rawCapture
  const background = { 'record.raw-mode': actions.rawCapture, ...live }
  const cameraToggle = useControl('record-context-camera-toggle', {
    ...config, 'record.raw-mode': actions.rawCapture, 'record.pause-on': actions.pauseOn, 'record.camera-none': noCamera,
  })
  // One answer per item: the ids are literal so the greying check can find each one.
  const gradient = useControl('record-context-background-gradient', background)
  const solid = useControl('record-context-background-solid', background)
  const blur = useControl('record-context-background-blur_screen', background)
  const none = useControl('record-context-background-none', background)
  const topLeft = useControl('record-context-camera-position-top_left', live)
  const topRight = useControl('record-context-camera-position-top_right', live)
  const bottomRight = useControl('record-context-camera-position-bottom_right', live)
  const bottomLeft = useControl('record-context-camera-position-bottom_left', live)
  const circle = useControl('record-context-camera-shape-circle', live)
  const rounded = useControl('record-context-camera-shape-rounded_rect', live)
  const reset = useControl('record-context-camera-layout-reset', live)

  return (
    <ContextMenu
      at={{ x: menu.x, y: menu.y }}
      label={menu.target === 'camera' ? 'Camera actions' : 'Composition actions'}
      items={menu.target === 'camera'
          ? [
            { type: 'label', label: 'Camera' },
            { label: 'Remove camera', 'data-cut-action': 'record-context-camera-toggle', availability: cameraToggle, hidden: cameraFact.state === 'absent', title: 'Remove the camera from this recording setup', onSelect: () => actions.onCameraEnabled(false) },
            { type: 'separator' },
            { type: 'label', label: 'Position' },
            { label: cameraPositionLabel('top_left'), radio: true, checked: studio.camera.position === 'top_left', 'data-cut-action': 'record-context-camera-position-top_left', availability: topLeft, onSelect: () => actions.onCameraPosition('top_left') },
            { label: cameraPositionLabel('top_right'), radio: true, checked: studio.camera.position === 'top_right', 'data-cut-action': 'record-context-camera-position-top_right', availability: topRight, onSelect: () => actions.onCameraPosition('top_right') },
            { label: cameraPositionLabel('bottom_right'), radio: true, checked: studio.camera.position === 'bottom_right', 'data-cut-action': 'record-context-camera-position-bottom_right', availability: bottomRight, onSelect: () => actions.onCameraPosition('bottom_right') },
            { label: cameraPositionLabel('bottom_left'), radio: true, checked: studio.camera.position === 'bottom_left', 'data-cut-action': 'record-context-camera-position-bottom_left', availability: bottomLeft, onSelect: () => actions.onCameraPosition('bottom_left') },
            { type: 'separator' },
            { label: 'Circle', radio: true, checked: studio.camera.shape === 'circle', 'data-cut-action': 'record-context-camera-shape-circle', availability: circle, onSelect: () => actions.onCameraShape('circle') },
            { label: 'Rounded rectangle', radio: true, checked: studio.camera.shape === 'rounded_rect', 'data-cut-action': 'record-context-camera-shape-rounded_rect', availability: rounded, onSelect: () => actions.onCameraShape('rounded_rect') },
            { type: 'separator' },
            { label: 'Reset camera layout', 'data-cut-action': 'record-context-camera-layout-reset', availability: reset, onSelect: actions.onCameraReset },
          ]
          : [
            { type: 'label', label: 'Composition' },
            { type: 'label', label: 'Background' },
            { label: studioBackgroundPreset('gradient').label, radio: true, checked: studio.background === 'gradient', 'data-cut-action': 'record-context-background-gradient', availability: gradient, title: studioBackgroundPreset('gradient').description, onSelect: () => actions.onBackground('gradient') },
            { label: studioBackgroundPreset('solid').label, radio: true, checked: studio.background === 'solid', 'data-cut-action': 'record-context-background-solid', availability: solid, title: studioBackgroundPreset('solid').description, onSelect: () => actions.onBackground('solid') },
            { label: studioBackgroundPreset('blur_screen').label, radio: true, checked: studio.background === 'blur_screen', 'data-cut-action': 'record-context-background-blur_screen', availability: blur, title: studioBackgroundPreset('blur_screen').description, onSelect: () => actions.onBackground('blur_screen') },
            { label: studioBackgroundPreset('none').label, radio: true, checked: studio.background === 'none', 'data-cut-action': 'record-context-background-none', availability: none, title: studioBackgroundPreset('none').description, onSelect: () => actions.onBackground('none') },
            { type: 'separator' },
            { label: cameraVisible ? 'Remove camera' : 'Add camera', 'data-cut-action': 'record-context-camera-toggle', availability: cameraToggle, hidden: cameraFact.state === 'absent', title: cameraVisible ? 'Remove the camera from this recording setup' : 'Add a separate, editable camera take', onSelect: () => actions.onCameraEnabled(!cameraVisible) },
          ]}
      data-cut-record-composition-menu
      onClose={onClose}
      onEmpty={(info) => { if (info.answer) toast.show({ tone: 'info', text: info.answer.reason, key: `record-menu-${info.answer.rule}` }) }}
    />
  )
}
