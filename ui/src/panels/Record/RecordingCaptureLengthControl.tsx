import type { ControlAnswer } from '../../lib/availability/types'
import { Segmented } from '../../ds/controls'
import { DUR_PRESETS } from './recordingUiModel'

interface RecordingCaptureLengthControlProps {
  /** The chosen cap in milliseconds; null means no limit. */
  capMs: number | null
  availability: ControlAnswer
  onChange: (capMs: number | null) => void
}

/**
 * The five capture-length choices. They sit in a rail 290 to 330 px wide (234 px of it inside the card's
 * padding on windows of 1360 px or less), where the five labels at the roomy size were cut to "No li…".
 * The compact size keeps them on one line in the normal rail; the wrap variant puts them on a second
 * row in a narrower rail instead of cutting a word. See recordingCaptureLengthFit.test.ts for the width model.
 */
export function RecordingCaptureLengthControl({ capMs, availability, onChange }: RecordingCaptureLengthControlProps) {
  return (
    <div className="rec__field rec__field--length">
      <span className="rec__label">Capture length</span>
      <Segmented
        label="Capture length"
        mode="toggle"
        size="sm"
        variant="wrap"
        value={String(capMs)}
        onChange={(value) => onChange(value === 'null' ? null : Number(value))}
        options={DUR_PRESETS.map((d) => ({
          value: String(d.ms), label: d.label, availability,
          props: { 'data-cut-action': 'record-capture-length', 'data-cut-rec-dur': d.ms === null ? 'none' : d.ms },
        }))}
      />
    </div>
  )
}
