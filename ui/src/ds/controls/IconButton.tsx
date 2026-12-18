// Icon button (design 8.1 Icon button). One glyph, one action or toggle: toolbar, transport,
// close, mute/solo/lock in a track header.
//
//   <IconButton label="Mute Audio 1" glyph="M" size="track" pressed={muted} onClick={toggle} />
//   <IconButton label="Close" icon={<Icon name="close" />} onClick={close} />
//
// `label` is MANDATORY: it is the accessible name (aria-label) and says the action, never the
// state ("Mute Audio 1", not "Muted"); a toggle states its state with `pressed`. The tooltip
// repeats the label with the shortcut, or says `tooltip` when the help is longer than the name.
// Sizes: xs 24, sm 28, md 32 (default), lg 40.
// Keep track (20 × 18) for persistent controls in the fixed Timeline rail only. At xs the
// lock and menu overlap by 5 px in a 40 px audio lane and the overlay name is clipped.
// Preserve the rail and lane geometry shared with pointer placement and waveform drawing.
// Variants: quiet (default), secondary, primary, danger (red on hover only), record (a red dot
// as its glyph: never a red fill, owner decision 2026-11-26). `round` is the circular shape.

import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability, type ControlAvailabilityOptions, type ReasonPlace } from '../base'
import { IconSlot, isBusy, tipOf, type BusyProp } from './parts'
import { RecordDot } from './RecordDot'

export type IconButtonVariant = 'quiet' | 'secondary' | 'primary' | 'danger' | 'record'
export type IconButtonSize = 'track' | 'xs' | 'sm' | 'md' | 'lg'

export interface IconButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'aria-label' | 'children'> {
  ref?: Ref<HTMLButtonElement>
  /** The accessible name: the action ("Close", "Mute Audio 1"). Required. */
  label: string
  /** The glyph (any Icon node; it is scaled to the slot: 14 px at track and xs, 16 px otherwise). */
  icon?: ReactNode
  /** A one-letter glyph instead of an icon (the M and S of a track header). */
  glyph?: string
  size?: IconButtonSize
  variant?: IconButtonVariant
  round?: boolean
  /** Toggle form: aria-pressed. The name stays the same. */
  pressed?: boolean
  busy?: BusyProp
  availability?: ControlAnswer
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  onNext?: ControlAvailabilityOptions['onNext']
  /** Tooltip text when it says more than the label ("Hide the track in the preview and in the export"). */
  tooltip?: string
  shortcut?: string
  tipOpen?: boolean
}

export function IconButton({
  label, icon, glyph, size = 'md', variant = 'quiet', round, pressed, busy, availability, reasonPlace, onNext, tooltip, shortcut, tipOpen,
  className, ...rest
}: IconButtonProps) {
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), reason: reasonPlace, onNext, tip: tipOf(tooltip ?? label, shortcut, tooltip === undefined), tipOpen },
    { type: 'button' as const, ...rest, 'aria-label': label, ...(pressed !== undefined ? { 'aria-pressed': pressed } : {}) },
  )
  const mark = glyph !== undefined ? <span className="ds-iconbtn__glyph">{glyph}</span> : icon ?? (variant === 'record' ? <RecordDot /> : null)
  return (
    <>
      <button
        {...av.props}
        className={cx('ds-iconbtn', `ds-iconbtn--${variant}`, `ds-iconbtn--${size}`, round && 'ds-iconbtn--round', 'ds-focusable', 'ds-greyable', (variant === 'secondary' || variant === 'primary') && 'ds-greyable--filled', className)}
      >
        <IconSlot box={size === 'track' || size === 'xs' ? 'sm' : 'md'} busy={busy}>{mark}</IconSlot>
      </button>
      {av.reason}
      {av.tooltip}
    </>
  )
}
