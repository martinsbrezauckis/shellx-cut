// F6 moves between panels (design "Panel", keyboard): Shift+F6 goes back. The panels are the elements
// that Panel marks with data-ds-panel, in document order, the visible ones only. Moving lands on the first
// focusable thing of the panel's body (then of the panel), or, when the panel holds none, on the panel
// itself (given a temporary tabindex="-1" so it can take focus and a screen reader says its name).
//
//   useRegionCycling()      once, in the app shell (wave 2 mounts it); installs the document key handler
//   focusAdjacentPanel(from, 1)  the move itself, for a test or a menu command "Next panel"
//
// The handler never stops a key it does not use, ignores a key some other handler already took
// (defaultPrevented) and does nothing while a modal dialog is open (the app regions are inert then, so
// no panel is "visible" to it).

import { useEffect } from 'react'

export const PANEL_SELECTOR = '[data-ds-panel]'
const FOCUSABLE =
  'a[href],button:not([disabled]),input:not([disabled]):not([type="hidden"]),select:not([disabled]),textarea:not([disabled]),' +
  '[tabindex]:not([tabindex="-1"]),[contenteditable="true"],summary'

/** The index after a step, wrapping; -1 (focus is in no panel) goes to the first (forward) or the last (back). Pure. */
export function stepIndex(count: number, current: number, step: 1 | -1): number {
  if (count <= 0) return -1
  if (current < 0) return step === 1 ? 0 : count - 1
  return (current + step + count) % count
}

function isShown(element: HTMLElement): boolean {
  if (element.closest('[inert]') || element.closest('[hidden]')) return false
  const rect = element.getBoundingClientRect()
  return rect.width > 0 && rect.height > 0
}

export function visiblePanels(root: ParentNode = document): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(PANEL_SELECTOR)).filter(isShown)
}

/** Put focus in a panel. Returns false when it could not. */
export function focusPanel(panel: HTMLElement): boolean {
  const body = panel.querySelector<HTMLElement>('[data-ds-panel-body]')
  const target = body?.querySelector<HTMLElement>(FOCUSABLE) ?? (body?.hasAttribute('data-ds-scroll-stop') ? body : null) ?? panel.querySelector<HTMLElement>(FOCUSABLE)
  if (target) { target.focus(); return document.activeElement === target }
  const hadIndex = panel.hasAttribute('tabindex')
  if (!hadIndex) {
    panel.setAttribute('tabindex', '-1')
    panel.addEventListener('blur', () => panel.removeAttribute('tabindex'), { once: true })
  }
  panel.focus()
  return document.activeElement === panel
}

export function focusAdjacentPanel(from: Element | null, step: 1 | -1, root: ParentNode = document): boolean {
  const panels = visiblePanels(root)
  const current = from ? panels.findIndex((panel) => panel === from || panel.contains(from)) : -1
  const next = stepIndex(panels.length, current, step)
  return next >= 0 ? focusPanel(panels[next]) : false
}

export function useRegionCycling(): void {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'F6' || event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return
      if (focusAdjacentPanel(document.activeElement, event.shiftKey ? -1 : 1)) event.preventDefault()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  }, [])
}
