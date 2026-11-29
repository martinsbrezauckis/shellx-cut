// Focus helpers of the overlays family: which elements Tab can reach inside a surface, and where focus goes back
// to when it closes. (useBlockingOverlay has its own private list for the blocking surfaces; a menu or a
// non-modal popover needs the same question for itself.)

const TABBABLE = [
  'a[href]', 'button', 'input', 'select', 'textarea', 'summary', '[tabindex]',
].join(',')

/** Elements Tab reaches inside `root`: tabindex >= 0, not hidden, not natively disabled. aria-disabled controls
 * stay (they are focusable on purpose). */
export function tabbables(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(TABBABLE)].filter((element) => {
    if (element.tabIndex < 0) return false
    if ((element as HTMLButtonElement).disabled) return false
    if (element.getAttribute('aria-hidden') === 'true' || element.hidden) return false
    const rect = element.getBoundingClientRect()
    return rect.width > 0 || rect.height > 0
  })
}

/** The element that had focus when a surface opened, if it is a real, still attached, focusable element outside
 * the layer root (focus inside another layer cannot be returned to once that layer is gone). */
export function currentOpener(): HTMLElement | null {
  const active = typeof document === 'undefined' ? null : document.activeElement
  if (!(active instanceof HTMLElement) || active === document.body) return null
  return active
}

/** Put focus back on `target` when it is still in the document. */
export function restoreFocus(target: HTMLElement | null | undefined): void {
  if (target && target.isConnected) target.focus({ preventScroll: true })
}

/** True when the element is a text-like field whose arrow keys belong to it (caret, a number's spinner). */
export function ownsArrowKeys(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) return true
  if (target instanceof HTMLInputElement) return ['number', 'range', 'radio', 'date', 'time', 'datetime-local'].includes(target.type)
  return target.isContentEditable
}

/** True for a field whose own typing (letters, Space, Home, End, Backspace) the menu must leave alone. */
export function isTextEntry(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) return true
  if (target instanceof HTMLInputElement) return !['button', 'checkbox', 'radio', 'submit', 'reset', 'image', 'file', 'color', 'range'].includes(target.type)
  return target.isContentEditable
}

/** Where focus goes when a dialog, drawer or popover opens: the element the caller named, then one marked
 * `data-autofocus` (the SAFE action of a destructive question), then the first control of the body, then the first
 * control that is not the close button, then the surface itself. `body` is the element that holds the content. */
export function initialFocusTarget(surface: HTMLElement, body: HTMLElement | null, preferred?: HTMLElement | null): HTMLElement {
  if (preferred && surface.contains(preferred)) return preferred
  const marked = surface.querySelector<HTMLElement>('[data-autofocus]')
  if (marked) return marked
  const all = tabbables(surface).filter((element) => !element.classList.contains('ds-close'))
  const inBody = body ? all.find((element) => body.contains(element)) : undefined
  return inBody ?? all[0] ?? surface
}
