import { type ClipTransform } from '../../lib/client'
import InspectorSection from '../../components/inspector/InspectorSection'
import PropertyRow from '../../components/inspector/PropertyRow'
import { useClipTransform } from '../../components/inspector/useClipProp'
import { Segmented } from '../../ds/controls'
import { useControl } from '../../lib/availability'

export interface TransformSectionProps {
  clipId: string
  stored: ClipTransform | null | undefined
  isOverlay: boolean
  hideShape?: boolean
}

type Shape = NonNullable<ClipTransform['shape']>

function shapeFromInput(value: string, fallback: Shape): Shape {
  return value === 'rect' || value === 'circle' || value === 'rounded' ? value : fallback
}

export default function TransformSection({ clipId, stored, isOverlay, hideShape = false }: TransformSectionProps) {
  const { transform, commitField, commitShape, resetAll } = useClipTransform(clipId, stored)
  const isIdentity = transform.x === 0 && transform.y === 0 && transform.scale === 1 && transform.opacity === 1 && (!transform.shape || transform.shape === 'rect')
  // The engine accepts a shape only on clips above the first video track: on the base track the
  // choice stays in its place, greyed with the reason (a professional looks for it there).
  const shapeAnswer = useControl('transform-shape', { 'inspector.shape-base-track': !isOverlay })
  const shape = shapeFromInput(transform.shape ?? 'rect', 'rect')

  return (
    <InspectorSection
      title="Transform & motion"
      sectionKey="transform"
      summary={isIdentity ? 'Default position and scale' : 'Transform adjusted'}
      summaryTone={isIdentity ? 'neutral' : 'active'}
      atDefault={isIdentity}
      onReset={() => void resetAll()}
    >
      {!hideShape && (
        <Segmented
          label="Shape"
          value={shape}
          onChange={(next) => void commitShape(shapeFromInput(next, shape))}
          options={[
            { value: 'rect', label: 'Rectangle', availability: shapeAnswer, props: { 'data-cut-action': 'transform-shape', 'data-cut-transform-shape': 'rect' } },
            { value: 'circle', label: 'Circle', availability: shapeAnswer, props: { 'data-cut-action': 'transform-shape', 'data-cut-transform-shape': 'circle' } },
            { value: 'rounded', label: 'Rounded', availability: shapeAnswer, props: { 'data-cut-action': 'transform-shape', 'data-cut-transform-shape': 'rounded' } },
          ]}
          size="sm"
          block
        />
      )}
      <PropertyRow
        label="Position X" propKey="transform-x"
        value={transform.x} min={0} max={1} step={0.01} default={0}
        onCommit={(v) => void commitField('x', v)}
      />
      <PropertyRow
        label="Position Y" propKey="transform-y"
        value={transform.y} min={0} max={1} step={0.01} default={0}
        onCommit={(v) => void commitField('y', v)}
      />
      <PropertyRow
        label="Scale" propKey="transform-scale" unit="%"
        value={Math.round(transform.scale * 100)} min={1} max={100} step={1} default={100}
        onCommit={(v) => void commitField('scale', v / 100)}
      />
      {/* Opacity works on every video clip: on the first video track the renderer fades the clip against black. */}
      <PropertyRow
        label="Opacity" propKey="transform-opacity" unit="%"
        value={Math.round(transform.opacity * 100)} min={0} max={100} step={1} default={100}
        onCommit={(v) => void commitField('opacity', v / 100)}
      />
    </InspectorSection>
  )
}
