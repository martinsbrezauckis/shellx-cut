// Panel (design "Panel"): a framed region of the workspace with a header (title and actions), an optional
// toolbar strip, a body that owns the scroll and an optional footer. Panels are divided by hairlines,
// never by shadows. It is a labelled region (role region, named by its title), so F6 can move between
// panels (panelFocus.ts) and a screen reader lists them.
//
//   <Panel title="Projects" actions={<>...</>} data-cut-panel="projects">...body...</Panel>
//
// Today's `.panel > .panel__header + .panel__body` becomes this one component (migration map: panel,
// panel__header, panel__body). Every unknown prop goes on the root, so `data-cut-panel`, `data-panel`,
// `id`, `onKeyDown`, `tabIndex` of today's sites keep working; `className` is appended.
//
// GREYING.md P5: a body or a toolbar that gives way to its sentence keeps its place.
//   replacement          drawn in the BODY instead of the children (the body is the flex child that fills
//                        the panel, so the panel keeps its size by itself)
//   toolbarReplacement   drawn in the TOOLBAR strip instead of its controls, at the strip's height (SwapBox)
// The Panel never draws the sentence itself: the place gives it (a ReasonLine, or an AvailabilityGroup
// with blocked="replace"), because the words come only from the rules.
//
// Loading, empty and failed states are the feedback family's (skeleton, empty state, notice with Retry):
// pass them as `replacement` or as children. `busy` marks the body aria-busy while work runs.
// Imports: React, ds/base and the other containers only.

import type { HTMLAttributes, ReactNode, Ref } from 'react'
import { cx, useStableId } from '../base'
import { ScrollArea } from './ScrollArea'
import { SwapBox } from './SwapBox'

export interface PanelProps extends Omit<HTMLAttributes<HTMLElement>, 'title'> {
  ref?: Ref<HTMLElement>
  /** The header's title (an overline). Leave out for a panel with no header; then give `label`. */
  title?: ReactNode
  /** The accessible name when there is no visible title (or the title is not plain text). */
  label?: string
  /** framed: rounded, in a page. flush: a full-height rail with one right border. */
  variant?: 'framed' | 'flush'
  /** The header's right side: icon buttons, a count, a collapse button. */
  actions?: ReactNode
  /** A strip under the header (filters, a tab row, a toolbar). */
  toolbar?: ReactNode
  toolbarReplacement?: ReactNode
  footer?: ReactNode
  /** Drawn in the body instead of the children (a sentence, an empty state). */
  replacement?: ReactNode
  /** The panel's own work runs: the body is aria-busy. */
  busy?: boolean
  /** The root element: section (default), aside or div. */
  as?: 'section' | 'aside' | 'div'
  /** false: the body does not scroll (a canvas, a nested layout that scrolls itself). It pads like the scrolling body unless `padded={false}`. */
  scroll?: boolean
  /** false: no padding in the body (a list that touches the edges). */
  padded?: boolean
  bodyClassName?: string
  bodyProps?: HTMLAttributes<HTMLDivElement> & { ref?: Ref<HTMLDivElement> }
  titleId?: string
}

export function Panel({
  title, label, variant = 'framed', actions, toolbar, toolbarReplacement, footer, replacement, busy, as: Tag = 'section',
  scroll = true, padded = true, bodyClassName, bodyProps, titleId, className, children, ref, role, ...rest
}: PanelProps) {
  const ownTitleId = useStableId('ds-panel-title')
  const headingId = titleId ?? ownTitleId
  const hasHeader = (title !== undefined && title !== null && title !== false) || Boolean(actions)
  const named = label ?? undefined
  const body = replacement !== undefined && replacement !== null && replacement !== false ? replacement : children
  const { className: bodyOwnClass, ...bodyRest } = bodyProps ?? {}
  return (
    <Tag
      {...rest}
      ref={ref as Ref<HTMLDivElement>}
      role={role ?? (Tag === 'div' ? 'region' : undefined)}
      aria-label={named}
      aria-labelledby={named ? undefined : title ? headingId : undefined}
      className={cx('ds-panel', `ds-panel--${variant}`, className)}
      data-ds-panel=""
    >
      {hasHeader && (
        <div className="ds-panel__head">
          {title ? <span id={headingId} className="ds-panel__title">{title}</span> : <span className="ds-panel__title" />}
          {actions ? <span className="ds-panel__actions">{actions}</span> : null}
        </div>
      )}
      {(toolbar !== undefined || toolbarReplacement !== undefined) && (
        <SwapBox className="ds-panel__toolbar" replacement={toolbarReplacement}>{toolbar}</SwapBox>
      )}
      {scroll ? (
        <ScrollArea
          {...bodyRest}
          axis="both"
          className={cx('ds-panel__body', padded && 'ds-panel__body--padded', bodyClassName, bodyOwnClass)}
          label={named ?? bodyRest['aria-label']}
          labelledBy={named ? undefined : title ? headingId : bodyRest['aria-labelledby']}
          aria-busy={busy || undefined}
          data-ds-panel-body=""
        >
          {body}
        </ScrollArea>
      ) : (
        <div
          {...bodyRest}
          className={cx('ds-panel__body', 'ds-panel__body--fixed', padded && 'ds-panel__body--padded', bodyClassName, bodyOwnClass)}
          aria-busy={busy || undefined}
          data-ds-panel-body=""
        >
          {body}
        </div>
      )}
      {footer ? <div className="ds-panel__foot">{footer}</div> : null}
    </Tag>
  )
}
