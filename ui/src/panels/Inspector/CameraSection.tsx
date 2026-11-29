import { useEffect, useState } from 'react'
import InspectorSection from '../../components/inspector/InspectorSection'
import PropertyRow from '../../components/inspector/PropertyRow'
import { type ClipTransform } from '../../lib/client'
import { runUserVerb } from '../../lib/userActionFeedback'
import { useControl } from '../../lib/availability'
import { Button, Segmented } from '../../ds/controls'
import { CAMERA_RING, cameraPreset, cameraTransform, type CameraPosition } from './cameraSectionModel'
import './camera.css'

interface CameraSectionProps {
  clip: string
  stored?: ClipTransform | null
  width: number
  height: number
}
const POSITIONS: Array<[CameraPosition, string]> = [
  ['top_left', 'Top left'], ['top_right', 'Top right'], ['centre', 'Center'],
  ['bottom_left', 'Bottom left'], ['bottom_right', 'Bottom right'],
]
const SHAPES = [['circle', 'Circle'], ['rounded', 'Rounded'], ['rect', 'Rectangle']] as const

export default function CameraSection({ clip, stored, width, height }: CameraSectionProps) {
  const [transform, setTransform] = useState(() => cameraTransform(stored, {}))
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState('')
  const ringUnavailable = !transform.shape || transform.shape === 'rect'
  useEffect(() => { setTransform(cameraTransform(stored, {})); setNote('') }, [clip, stored])

  // Inside the track-locked group each answer is the group's.
  const positionAnswer = useControl('camera-position')
  const sizeAnswer = useControl('camera-size')
  const shapeAnswer = useControl('camera-shape')
  const ringAnswer = useControl('camera-ring', { 'inspector.ring-needs-shape': ringUnavailable })
  const resetAnswer = useControl('camera-reset')

  async function write(patch?: Partial<ClipTransform>) {
    if (busy) return
    setBusy(true)
    setNote('')
    try {
      const next = cameraTransform(transform, patch ?? {})
      const result = patch
        ? await runUserVerb('edit.transform', { clip, ...next }, 'Could not change camera.')
        : await runUserVerb('screen_record.camera_reset', { clip }, 'Could not reset camera.')
      if (!result?.ok) setNote(result?.error?.message || 'Could not change camera.')
      else {
        if (patch) setTransform(next)
        document.dispatchEvent(new CustomEvent('cut:show-composed'))
      }
    } catch (error) {
      setNote(error instanceof Error ? error.message : 'Could not change camera.')
    } finally { setBusy(false) }
  }

  return (
    <InspectorSection title="Camera" sectionKey="camera">
      <div className="insp__camera-stack">
        <div className="insp__label">Position</div>
        <div className="insp__camera-positions" role="group" aria-label="Camera position">
          {POSITIONS.map(([position, label]) => (
            <Button
              data-cut-camera-position={position}
              data-cut-action="camera-position"
              key={position}
              size="sm"
              className={`insp__camera-${position}`}
              availability={positionAnswer}
              onClick={() => void write(cameraPreset(position, transform.scale, width, height))}
            >{label}</Button>
          ))}
        </div>
        <PropertyRow label="Size" propKey="camera-size" unit="%"
          value={Math.round(transform.scale * 100)} min={5} max={50} step={1} default={20}
          availability={sizeAnswer} onCommit={(value) => void write({ scale: value / 100 })} />
        <div className="insp__label" id="camera-shape-label">Shape</div>
        <Segmented
          aria-labelledby="camera-shape-label"
          size="sm"
          block
          value={transform.shape ?? 'rect'}
          onChange={(shape) => {
            const kind = shape as 'circle' | 'rounded' | 'rect'
            void write({ shape: kind, radius: kind === 'rounded' ? .18 : undefined })
          }}
          options={SHAPES.map(([shape, label]) => ({
            value: shape, label, availability: shapeAnswer, props: { 'data-cut-camera-shape': shape },
          }))}
        />
        <Button data-cut-action="camera-ring" pressed={!!transform.ring} reasonPlace="inline"
          availability={ringAnswer}
          onClick={() => void write({ ring: transform.ring ? undefined : CAMERA_RING })}>Ring</Button>
        <Button data-cut-action="camera-reset" availability={resetAnswer} onClick={() => void write()}>Back to as recorded</Button>
        <p className="insp__hint">Move it on the preview, cut or hide it like any clip.</p>
        {note && <p className="insp__hint insp__hint--error" role="status">{note}</p>}
      </div>
    </InspectorSection>
  )
}
