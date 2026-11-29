// app/EdgeTab.tsx — the slim strip at a window edge that brings a collapsed side panel back
// (the sidebar on the left, the Tools rail on the right).
// Role: a hand-made control on purpose (no shared component draws a vertical word with a count
// badge; coordinator ruling F10), drawn with tokens (`.app__side-expand*` in shell.css) and wired
// through the base layer's `useControlAvailability` like every other control, so it is
// addressable, has a tooltip on hover and focus, and could be greyed by a rule.
// Callers: AppWorkspace.tsx (left), AppRightRail.tsx (right).

import type { ButtonHTMLAttributes } from 'react'
import { cx, useControlAvailability } from '../ds/base'
import { Icon } from '../icons'

export interface EdgeTabProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'children'> {
  side: 'left' | 'right'
  /** The vertical word ("Sidebar", "Tools"). */
  word: string
  /** The tooltip: what the tab brings back. */
  tooltip: string
  /** A count badge ("1" when a clip is selected) and the highlight that goes with it. */
  badge?: string
}

export default function EdgeTab({ side, word, tooltip, badge, className, ...rest }: EdgeTabProps) {
  const av = useControlAvailability({ tip: { label: tooltip } }, { type: 'button' as const, ...rest })
  const classes = cx('app__side-expand', `app__side-expand--${side}`, badge !== undefined && 'app__side-expand--has-selection', 'ds-focusable', className)
  const inner = (
    <>
      <Icon name={side === 'left' ? 'collapseRight' : 'collapseLeft'} size={14} />
      {badge !== undefined && <span className="app__side-expand-selection" aria-hidden="true">{badge}</span>}
      <span className="app__side-expand-label">{word}</span>
    </>
  )
  // Two literal ids (the coverage audit reads them as text): the sidebar's and the rail's.
  return (
    <>
      {side === 'left'
        ? <button {...av.props} data-cut-action="expand-left" className={classes}>{inner}</button>
        : <button {...av.props} data-cut-action="expand-rail" className={classes}>{inner}</button>}
      {av.reason}
      {av.tooltip}
    </>
  )
}
