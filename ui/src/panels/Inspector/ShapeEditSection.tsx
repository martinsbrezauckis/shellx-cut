import { useState } from 'react'
import { callVerb, type VerbArgs } from '../../lib/client'
import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { ColorField, Select, TextField } from '../../ds/inputs'
import { failureText } from './inspectorFeedback'

const SHAPE_KINDS = [
  { kind: 'rect', label: 'Rectangle' },
  { kind: 'ellipse', label: 'Ellipse' },
  { kind: 'line', label: 'Line' },
  { kind: 'arrow', label: 'Arrow' },
] as const
type ShapeKind = (typeof SHAPE_KINDS)[number]['kind']

function shapeKindFromInput(value: string, fallback: ShapeKind): ShapeKind {
  for (const option of SHAPE_KINDS) {
    if (option.kind === value) return option.kind
  }
  return fallback
}

const HEX = /^#[0-9a-fA-F]{6}$/
const DEFAULT_COLOR = '#ffffff'

export interface ShapeEditSectionProps {
  clipId: string
  kind: string
  label: string
  color: string
}

/** Selected shape clip editor. Re-renders the placed shape in place via shape.update. */
export default function ShapeEditSection({
  clipId,
  kind,
  label,
  color,
}: ShapeEditSectionProps) {
  const [kindDraft, setKindDraft] = useState<ShapeKind>(shapeKindFromInput(kind, 'rect'))
  const [labelDraft, setLabelDraft] = useState(label)
  // '' = the person has not picked a colour: nothing is sent (as before). The
  // colour field only ever produces a valid #RRGGBB value.
  const [colorDraft, setColorDraft] = useState(HEX.test(color) ? color.toLowerCase() : '')
  const [note, setNote] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const colorChanged = colorDraft !== '' && colorDraft.toLowerCase() !== color.trim().toLowerCase()
  const dirty = kindDraft !== kind || labelDraft.trim() !== label.trim() || colorChanged
  // Inside the track-locked group each answer is the group's.
  const kindAnswer = useControl('shape-edit-kind')
  const labelAnswer = useControl('shape-edit-label')
  const colorAnswer = useControl('shape-edit-color')
  const saveAnswer = useControl('shape-save', { 'inspector.nothing-to-save-shape': !dirty })
  const save = async () => {
    if (!dirty || busy) return
    setBusy(true)
    setNote(null)
    const payload: VerbArgs['shape.update'] = {
      clip: clipId,
      rationale: 'inspector: edit shape',
    }
    if (kindDraft !== kind) payload.shape = kindDraft
    if (labelDraft.trim() !== label.trim()) payload.label = labelDraft.trim()
    if (colorChanged) payload.fill = colorDraft
    const r = await callVerb('shape.update', payload)
    setBusy(false)
    if (r.ok) {
      setNote('Shape updated')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setNote(failureText(r, 'The shape could not be updated. Try again.'))
    }
    setTimeout(() => setNote(null), 4000)
  }
  return (
    <div className="insp__group" data-cut-inspector-group="shape-edit">
      <div className="insp__group-title">Shape</div>
      <div className="insp__field">
        <span className="insp__label" id="shape-kind-label">Type</span>
        <Select
          id="shape-kind"
          data-cut-shape-edit-kind
          aria-label="Shape type"
          value={kindDraft}
          availability={kindAnswer}
          options={SHAPE_KINDS.map((k) => ({ value: k.kind, label: k.label }))}
          onChange={(value) => setKindDraft(shapeKindFromInput(value, kindDraft))}
        />
      </div>
      <div className="insp__field">
        <TextField prose
          data-cut-shape-edit-label
          label="Label"
          value={labelDraft}
          placeholder="Label text… (optional)"
          availability={labelAnswer}
          onChange={(e) => setLabelDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) void save()
          }}
        />
      </div>
      <div className="insp__field">
        <ColorField
          data-cut-shape-edit-color
          label="Color"
          swatchLabel="Shape color"
          value={colorDraft || DEFAULT_COLOR}
          availability={colorAnswer}
          onChange={(hex) => setColorDraft(hex.toLowerCase())}
        />
      </div>
      <div className="insp__row">
        <Button
          data-cut-action="shape-save"
          tooltip="Re-render this shape with the edited properties."
          busy={busy}
          availability={saveAnswer}
          onClick={() => void save()}
        >{busy ? 'Saving…' : 'Save shape'}</Button>
      </div>
      <p className="insp__hint">Change the shape, label or color here. Position and stroke are in the Shape tool.</p>
      {note && <p className="insp__hint" data-cut-shape-edit-note>{note}</p>}
    </div>
  )
}
