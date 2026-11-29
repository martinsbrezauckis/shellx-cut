import { useState } from 'react'
import { Button } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { Icon } from '../../icons'
import { useControl } from '../../lib/availability/Greying'
import { conditionsOf } from './clipMenuFacts'
import { parseSpeedFactor, SPEED_FACTOR_MAX, SPEED_FACTOR_MIN, speedFactorReason } from './speedFactor'

interface CustomSpeedMenuEditorProps {
  current: number
  /** The rule that greys the whole row (a speed ramp greys the field and Apply together), or null. */
  rampRule?: string | null
  onApply: (factor: number) => void
  onClose: () => void
}

/** The custom-speed row of the clip menu's "Speed & time" fly-out: `edit.speed.factor` with the schema bounds shared by the
 * toolbar and the Inspector (`speedFactor.ts`), never a prompt. A number outside the range is the FIELD's error
 * (the rule's words come from `speedFactorReason`); Apply stays pressable and, with a bad number, explains instead of doing nothing. */
export default function CustomSpeedMenuEditor({ current, rampRule = null, onApply, onClose }: CustomSpeedMenuEditorProps) {
  const availability = useControl('clip-menu-speed-custom', conditionsOf(rampRule))
  const [draft, setDraft] = useState(String(current))
  const error = speedFactorReason(draft)
  const submit = () => {
    const factor = parseSpeedFactor(draft)
    if (factor === null) return
    onApply(factor)
    onClose()
  }
  return (
    <div className="tl-ctx__speed-editor" data-cut-custom-speed-editor>
      <TextField
        size="sm"
        label="Custom speed"
        type="number"
        min={SPEED_FACTOR_MIN}
        max={SPEED_FACTOR_MAX}
        step="any"
        data-cut-custom-speed-input=""
        value={draft}
        availability={availability}
        invalid={!!error}
        errorText={error ?? undefined}
        help={error ? undefined : `Pitch stays natural · ${SPEED_FACTOR_MIN}×–${SPEED_FACTOR_MAX}×`}
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); submit() } }}
      />
      <Button
        size="sm"
        data-cut-ctx="speed-custom"
        data-cut-action="clip-menu-speed-custom"
        availability={availability}
        tooltip={error ?? `Apply ${parseSpeedFactor(draft)}× with pitch preserved`}
        icon={<Icon name="return" size={14} />}
        onClick={submit}
      >
        Apply
      </Button>
    </div>
  )
}
