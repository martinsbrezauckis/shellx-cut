// Spinner (design "Progress and busy", variant spinner): the small turning mark
// that takes an icon's place while the control's own work runs. Same box as the
// icon it replaces, so the control keeps its width. It takes the colour of the
// text around it (never a fixed grey on a coloured fill) and keeps turning
// under reduced motion (it carries meaning; --spin-duration is not zeroed).
// Decorative by default: the busy control carries aria-busy and its label.
// The rest of Progress (bars, job rows) belongs to the feedback family.

import { LoaderCircle } from 'lucide-react'
import { cx } from './cx'

export type SpinnerSize = 'sm' | 'md' | 'lg'

/** Pixel size per step for the icon's stroke math only (absoluteStrokeWidth,
 * as icons/Icon.tsx does); the box itself comes from --icon-sm/md/xl in CSS. */
const ICON_PX: Record<SpinnerSize, number> = { sm: 14, md: 16, lg: 20 }

export interface SpinnerProps {
  /** sm 14 px (in xs/sm controls), md 16 px (default), lg 20 px. */
  size?: SpinnerSize
  /** Only when the spinner stands alone and nothing else names the wait. */
  label?: string
  className?: string
}

export function Spinner({ size = 'md', label, className }: SpinnerProps) {
  return (
    <LoaderCircle
      className={cx('ds-spinner', `ds-spinner--${size}`, className)}
      size={ICON_PX[size]}
      strokeWidth={2}
      absoluteStrokeWidth
      focusable="false"
      data-ds-spinner=""
      {...(label ? { role: 'img', 'aria-label': label } : { 'aria-hidden': true })}
    />
  )
}
