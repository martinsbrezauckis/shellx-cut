// The layer: one portal root for everything that floats (tooltip, popover,
// menu, Select's list, context menu, dialog, toast) and one z-order for them,
// taken from the layer tokens (base.css):
//
//   dialog            --z-modal            (121) its scrim is its own layer element
//   popover, menu     --z-modal + 1        (122) above any dialog they open from,
//                                                level with today's context menus
//   toast             --z-toast            (200)
//   tooltip           --z-toast + 1        (201) describes what is under the pointer
//
// The root is the last child of <body>, OUTSIDE [data-cut-app-root]. So:
// - useBlockingOverlay keeps its contract: a dialog of today's app inerts the
//   app regions it covers; the layer root is never made inert, so the tooltip
//   of a control inside that dialog still shows. A dialog portalled here makes
//   the whole app inert (its own branch is outside the app root), as it should.
// - Layers at the same z stack in the order they opened (later = on top).
// - React events still bubble through the React tree out of a portal: a
//   floating thing that owns Escape or Tab stops their propagation, or a
//   blocking overlay it was opened from would also act on them.
// The theme is on <html>, so the layer inherits it; the dark media scope
// (.ds-on-media) is NOT inherited across the portal, so a floating element
// takes it from its anchor (scopeOf).

import { useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'

export type LayerKind = 'popover' | 'menu' | 'dialog' | 'toast' | 'tooltip'

const ROOT_ATTRIBUTE = 'data-ds-layer-root'

/** The one layer root (created on first use). */
export function layerRoot(): HTMLElement {
  const existing = document.querySelector<HTMLElement>(`[${ROOT_ATTRIBUTE}]`)
  if (existing) return existing
  const root = document.createElement('div')
  root.className = 'ds-layers'
  root.setAttribute(ROOT_ATTRIBUTE, '')
  document.body.appendChild(root)
  return root
}

/** The classes of a floating element of this kind (position and z-order). */
export function layerClassName(kind: LayerKind): string {
  return `ds-layer ds-layer--${kind}`
}

/** The colour scope a floating element must carry so it looks like its anchor:
 * the dark media scope, and a theme set on a subtree (a sheet, a preview). */
export function scopeOf(anchor: Element | null | undefined): { media: boolean; theme?: string } {
  if (!anchor) return { media: false }
  // The media scope is dark whatever the theme: a theme attribute next to it would win (tokens.css order).
  if (anchor.closest('.ds-on-media') !== null) return { media: true }
  const themed = anchor.closest('[data-theme]')
  return {
    media: false,
    ...(themed && themed !== document.documentElement ? { theme: themed.getAttribute('data-theme') ?? undefined } : {}),
  }
}

const hasDocument = () => typeof document !== 'undefined' && typeof document.createElement === 'function'

/** Renders its children into the layer root; nothing on the server (portals
 * need the document; the shared components are also drawn by markup tests). */
export function Layer({ children }: { children: ReactNode }) {
  const [root] = useState<HTMLElement | null>(() => (hasDocument() ? layerRoot() : null))
  return root ? createPortal(children, root) : null
}
