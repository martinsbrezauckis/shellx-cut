// app/railDismiss.ts — which presses collapse the floating Tools rail.
// Role: the rail that floats over the editor closes when the person presses anywhere outside it.
// The shared menus, popovers, dialogs and toasts are drawn in the layer root, OUTSIDE the app and
// so outside the rail: a press on an item of a menu that opened from inside the rail must not
// close the rail under it. Pure on anything with `closest`/`contains`, so it is tested without a DOM.

/** The layer root of the shared components (`ds/base/layer.tsx`). */
export const LAYER_ROOT_SELECTOR = '[data-ds-layer-root]'

export interface PressTarget {
  closest(selector: string): unknown
}

export function pressClosesRail(target: PressTarget | null, railContains: (target: PressTarget) => boolean): boolean {
  if (!target) return false
  if (railContains(target)) return false
  if (target.closest('[data-cut-action="expand-rail"]')) return false
  if (target.closest('[data-cut-timeline-automation]')) return false
  // At smaller widths More owns Automate. Collapsing the rail on the
  // pointer press can move More before the click reaches it.
  if (target.closest('[data-cut-action="timeline-more"]')) return false
  if (target.closest(LAYER_ROOT_SELECTOR)) return false
  return true
}
