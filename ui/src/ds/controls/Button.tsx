// Button (design 8.1 Button). Starts one action. The most used control of the product:
//
//   <Button variant="primary" icon={<Icon name="play" />} availability={answer} onClick={run}>Render</Button>
//
// Variants: primary, secondary (default), quiet, cut, danger, record, media, link.
// `cut` and `media` draw the SAME blue on purpose (the design reference gives both --cut-deep #1d4ed8 = --media-action-bg #1d4ed8, white label, in
// Dark and Light): `cut` is the affirmative action of a view in the app's own chrome (QC run, Check scopes); `media` is the action laid over the
// dark monitor (Preview source), a separate fill so a later change of the monitor action does not move the chrome. Use `cut` outside the
// monitor and `media` on it; a screen that wants a different look takes another variant, not a different blue.
// Sizes: sm 28, md 32 (default), lg 40. Toggle form: `pressed` (aria-pressed; the name never
// changes). `busy`: this button's OWN work runs (spinner in the icon place, aria-busy, repeats
// ignored). `availability`: the answer of useControl or a group (greyed with a reason; never
// the native `disabled`). The record variant (owner decision 2026-11-26): an ordinary
// control with a red dot, never a red fill; its default size is lg.
//
// Wiring is the base layer's one call (useControlAvailability); every native prop of
// today's sites (data-cut-*, aria-*, id, handlers, ref) goes to the <button> through it.
// `title` and `disabled` are NOT props: the name/shortcut is `tooltip` + `shortcut` (one
// tooltip, drawn by the base layer), and a control that cannot run takes an `availability`.

import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability, type ControlAvailabilityOptions, type ReasonPlace } from '../base'
import { RecordDot } from './RecordDot'
import { IconSlot, isBusy, plainText, tipOf, useCutOffText, type BusyProp } from './parts'

export type ButtonVariant = 'primary' | 'secondary' | 'quiet' | 'cut' | 'danger' | 'record' | 'media' | 'link'
export type ButtonSize = 'sm' | 'md' | 'lg'

export interface ButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled'> {
  ref?: Ref<HTMLButtonElement>
  /** Default `secondary`. */
  variant?: ButtonVariant
  /** Default `md` (`lg` for the record variant). */
  size?: ButtonSize
  /** The icon before the label (any Icon node; it is scaled to the slot). */
  icon?: ReactNode
  /** An icon after the label (a caret, an external-link mark). */
  iconRight?: ReactNode
  /** Toggle form: aria-pressed; the look of a chosen control. */
  pressed?: boolean
  /** The button's own work runs. true: spinner in the icon place. 'quiet': aria-busy and repeats ignored, icon stays. */
  busy?: BusyProp
  /** The answer of useControl (or a group) for this button. */
  availability?: ControlAnswer
  /** Where the reason of a greyed button shows. Default `tooltip`; `inline` draws the Reason line beside the button. */
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  /** inline place only: offer the rule's next step on the line. */
  onNext?: ControlAvailabilityOptions['onNext']
  /** Tooltip text: the name or a short help sentence ("Step back one edit"). Not the accessible name. */
  tooltip?: ReactNode
  /** The shortcut shown in the tooltip as a key cap ("Ctrl+Z"). */
  shortcut?: string
  /** Fill the width of the parent. */
  block?: boolean
  /** Controlled tooltip, for the sheet and tests only. */
  tipOpen?: boolean
}

export function Button({
  variant = 'secondary', size, icon, iconRight, pressed, busy, availability, reasonPlace, onNext, tooltip, shortcut, block, tipOpen,
  className, children, ...rest
}: ButtonProps) {
  const level: ButtonSize = size ?? (variant === 'record' ? 'lg' : 'md')
  const isLink = variant === 'link'
  const [labelRef, cutOff] = useCutOffText<HTMLSpanElement>(!isLink)
  // The name of the tooltip: the caller's, else the visible label (only when a shortcut is shown with it, or when the label is cut off).
  const tipLabel = tooltip ?? (shortcut !== undefined ? plainText(children) : undefined) ?? cutOff ?? undefined
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), reason: reasonPlace, onNext, tip: tipOf(tipLabel, shortcut, tooltip === undefined), tipOpen },
    { type: 'button' as const, ...rest, ...(pressed !== undefined ? { 'aria-pressed': pressed } : {}) },
  )
  const hasIcon = icon !== undefined && icon !== null && icon !== false
  const lead = variant === 'record' && !hasIcon ? <RecordDot /> : icon
  const leading = lead !== undefined && lead !== null && lead !== false
  const iconBox = level === 'lg' ? 'lg' : 'md'
  return (
    <>
      <button
        {...av.props}
        className={cx(
          isLink ? 'ds-link' : 'ds-btn', !isLink && `ds-btn--${variant}`, !isLink && `ds-btn--${level}`, block && 'ds-btn--block',
          'ds-focusable', 'ds-greyable', !isLink && 'ds-greyable--filled', className,
        )}
      >
        {(leading || (busy === true && !isLink)) && <IconSlot box={iconBox} busy={busy}>{lead}</IconSlot>}
        {children !== undefined && children !== null && children !== false && <span className="ds-btn__label" ref={labelRef}>{children}</span>}
        {iconRight ? <IconSlot box={iconBox}>{iconRight}</IconSlot> : null}
      </button>
      {av.reason}
      {av.tooltip}
    </>
  )
}
