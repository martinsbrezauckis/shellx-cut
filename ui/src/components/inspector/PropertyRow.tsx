// components/inspector/PropertyRow — the compact, uniform building block of
// the Inspector.
//
// ROW GRAMMAR (left→right): label · numeric field · slider · reset-↺.
// One row drives ONE numeric property of the selected clip and maps 1:1 to a verb
// (agent-native preserved): the row never mutates project state itself — it reports
// the value via `onCommit`, and the CALLER fires the verb (so the verb stays the
// single writer, exactly like the chips/buttons it replaces).
//
// The field is the shared NumberField (unit drawn inside it, Enter/blur commit,
// Escape restores, arrows step), the slider the shared Slider, the reset the
// shared IconButton.
//
// ── WHY MODULE SCOPE (the single most important invariant) ────────────────────
// This component is declared at MODULE level, NOT inside the Inspector. A
// component defined inside another component gets a FRESH FUNCTION IDENTITY on
// every parent render, so React treats it as a different component type and
// UNMOUNTS + REMOUNTS its DOM subtree on each render. For a `<input type="range">`
// that is mid-drag, the remount tears down the native pointer-capture → the drag
// is INTERRUPTED and the slider "sticks"/freezes (the reproduced pointer-capture
// bug for the grade sliders). GradeSlider (`panels/Grade/index.tsx:71`) follows the
// same module-scope pattern. Keeping the
// component at module scope holds the input's React identity stable so a drag runs
// to completion. NEVER move this definition inside a component.
//
// ── COMMIT-ON-RELEASE (avoids op-log spam + cross-project frame-cache thrash) ──
// Dragging the slider updates LOCAL state only via `onChange` (smooth, no verb
// per pixel). The verb fires ONCE, through `onCommit`, when the drag or key run
// ends (slider) or on blur/Enter (field). Firing per `onChange` would append an op
// per frame and re-key the content-addressed frame cache on every step, so
// commit-on-release is load-bearing, not just tidy.
//
// GREYING: a row inside the track-locked group takes the group's answer (one
// `useControl` per part kind, ids below); the reset is greyed with the rule
// `inspector.nothing-to-reset` when the value is already the default. A caller may
// pass its own `availability` for the whole row.
//
// Deps: react, ds/inputs (NumberField, Slider), ds/controls (IconButton).
// Callers: panels/Inspector (Transform, Cropping, Fades, Speed, Volume, Camera).

import { createContext, useContext, useEffect, useState } from 'react'
import { Icon } from '../../icons'
import { IconButton } from '../../ds/controls'
import { NumberField, Slider } from '../../ds/inputs'
import { useControl, type ControlAnswer } from '../../lib/availability'

/** The Inspector invalidates its old rows before React removes them on a project switch. */
export const PropertyRowCommitAllowed = createContext<(() => boolean) | null>(null)

/** Props for one Inspector property row. */
export interface PropertyRowProps {
  /** Human label shown at the row start (e.g. "Position X"). */
  label: string
  /** Current committed value (the source of truth; the row re-seeds from it when
   *  it changes externally — e.g. the selection changes or a verb result lands). */
  value: number
  /** Slider/input minimum (inclusive). */
  min: number
  /** Slider/input maximum (inclusive). */
  max: number
  /** Slider/input step granularity. */
  step: number
  /** Optional unit suffix shown inside the field (e.g. "%", "px"). */
  unit?: string
  /** The value the reset (↺) returns to (the property's identity/default). */
  default: number
  /** LIVE callback on every drag/type tick — for an optional live preview. The
   *  row does NOT fire the verb here; it only mirrors the local value out. */
  onChange?: (value: number) => void
  /** COMMIT callback — fires ONCE on release / blur / Enter / reset. The caller
   *  turns this into the actual verb call (the row stays verb-free). */
  onCommit: (value: number) => void
  /** Grey the whole row (field, slider) with the caller's answer. Replaces the old
   *  `disabled`; a row inside a greyed group needs none. */
  availability?: ControlAnswer
  /** data-cut-* selector STEM for the gate + agent layer. The row stamps
   *  `data-cut-prop-input`, `-slider`, `-reset` with this value so a
   *  test can target one property unambiguously (e.g. "transform-x"). */
  propKey: string
}

/** Clamp `n` into [min,max]; the engine is the real validator, this only keeps the
 *  UI value sane before committing. */
function clamp(n: number, min: number, max: number): number {
  if (Number.isNaN(n)) return min
  return Math.min(max, Math.max(min, n))
}

/**
 * One uniform property row. MODULE SCOPE — see the file header for why moving this
 * inside a component freezes the slider mid-drag.
 *
 * Side effects: none beyond invoking the `onChange`/`onCommit` callbacks the
 * caller supplies. Holds a local numeric `draft` so the slider follows a drag or a
 * typed number before the one release/blur/Enter commit.
 */
export default function PropertyRow({
  label,
  value,
  min,
  max,
  step,
  unit,
  default: dflt,
  onChange,
  onCommit,
  availability,
  propKey,
}: PropertyRowProps) {
  const commitAllowed = useContext(PropertyRowCommitAllowed)
  // Local draft for smooth dragging/typing. The committed `value` is the source of
  // truth; the draft re-seeds whenever it changes externally.
  const [draft, setDraft] = useState<number>(value)
  useEffect(() => { setDraft(value) }, [value])
  // Inside a greyed group this is the group's answer; outside it is ready.
  const group = useControl('inspector-prop', {})
  const resetAnswer = useControl('inspector-prop-reset', { 'inspector.nothing-to-reset': draft === dflt })
  const rowAnswer = availability ?? group

  const live = (n: number) => {
    const c = clamp(n, min, max)
    setDraft(c)
    onChange?.(c)
  }
  const commit = (n: number) => {
    if (commitAllowed && !commitAllowed()) return
    const c = clamp(n, min, max)
    setDraft(c)
    onCommit(c)
  }

  return (
    <div className="pr" data-cut-prop={propKey}>
      <label className="pr__label" htmlFor={`pr-${propKey}`}>{label}</label>
      <NumberField
        id={`pr-${propKey}`}
        className="pr__num"
        data-cut-prop-input={propKey}
        size="sm"
        value={Number.isFinite(value) ? value : min}
        min={min}
        max={max}
        step={step}
        unit={unit}
        blurOnEnter
        onPreview={live}
        onCommit={commit}
        availability={rowAnswer}
      />
      <Slider
        className="pr__slider"
        data-cut-prop-slider={propKey}
        aria-label={label}
        size="sm"
        value={Number.isFinite(draft) ? draft : min}
        min={min}
        max={max}
        step={step}
        onChange={live}
        onCommit={commit}
        availability={rowAnswer}
      />
      <IconButton
        size="xs"
        label={`Reset ${label} to ${dflt}${unit ?? ''}`}
        icon={<Icon name="reset" size={14} />}
        data-cut-action="inspector-prop-reset"
        data-cut-prop-reset={propKey}
        availability={rowAnswer.state !== 'ready' ? rowAnswer : resetAnswer}
        onClick={() => commit(dflt)}
      />
    </div>
  )
}
