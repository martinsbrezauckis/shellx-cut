// A5-45 design decision. Editors need one-click fixed choices, including the marker's
// default, and a way to inspect brand colors without editing. ColorField alone opens
// a picker and allows arbitrary hex input. Share its presets as standalone buttons
// and use the same wrapping group for a read-only palette of named color samples.
import type { ReactNode } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability, useTooltip } from '../base'

interface ColorSwatchProps {
  label: string
  /** A null color selects the default. */
  color: string | null
  pressed: boolean
  onClick: () => void
  value?: string
  tooltip?: string
  availability?: ControlAnswer
}

export function ColorSwatch({ label, color, pressed, availability, tooltip, ...rest }: ColorSwatchProps) {
  const av = useControlAvailability(
    { availability, tip: { label: tooltip ?? label, nameOnly: !tooltip } },
    { type: 'button' as const, ...rest, 'aria-label': label, 'aria-pressed': pressed },
  )
  return <>
    <button {...av.props}
      className={cx('ds-color__preset ds-focusable ds-greyable', color === null && 'ds-color__preset--default')}
      style={{ backgroundColor: color ?? undefined }}
    />
    {av.reason}
    {av.tooltip}
  </>
}

function ColorSample({ color }: { color: string }) {
  const tip = useTooltip({ label: color, describe: false })
  return <>
    <span {...tip.anchorProps} role="img" aria-label={color} tabIndex={0}
      className="ds-color__sample ds-focusable" style={{ backgroundColor: color }} />
    {tip.node}
  </>
}

type ColorSwatchesProps = { label: string; className?: string } & (
  | { children: ReactNode; preview?: never }
  | { preview: readonly string[]; children?: never }
)

export function ColorSwatches({ label, className, children, preview, ...rest }: ColorSwatchesProps) {
  return (
    <div {...rest} className={cx('ds-color__presets', className)} role="group" aria-label={label}>
      {preview ? preview.map((color, i) => <ColorSample key={i} color={color} />) : children}
    </div>
  )
}
