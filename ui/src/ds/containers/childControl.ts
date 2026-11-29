// Is an event coming from a control INSIDE a container (a row, a card, a tree item) rather than from
// the container itself? A row that is greyed or that activates on a click must not refuse, swallow or
// act on the click or the key of a button it merely holds: that button has its own answer. The shared
// availability gate (ds/base) stops a refused click and key at the element it is spread on, which for a
// row would also catch the bubbling events of its children; every container of this family therefore
// asks this first and hands such an event to the caller's own handler instead of the gate.
//
// Pure: it reads only `target`, `currentTarget` and `closest`, so a test can call it with plain objects.

/** Elements that carry their own activation. The container itself is excluded by the caller (c !== currentTarget). */
export const OWN_ACTIVATION =
  'a[href],button,input,select,textarea,summary,[contenteditable="true"],' +
  '[role="button"],[role="checkbox"],[role="switch"],[role="radio"],[role="menuitem"],[role="tab"],[role="slider"],[role="spinbutton"],[role="combobox"]'

interface EventLike {
  target: unknown
  currentTarget: unknown
}

export function fromChildControl(event: EventLike): boolean {
  const target = event.target as { closest?: (selector: string) => unknown } | null
  const owner = event.currentTarget
  if (!target || typeof target.closest !== 'function' || !owner) return false
  const control = target.closest(OWN_ACTIVATION)
  if (!control || control === owner) return false
  const holder = owner as { contains?: (node: unknown) => boolean }
  return typeof holder.contains === 'function' ? holder.contains(control) : true
}

/** The handlers the availability gate takes over while a container is greyed or busy (the action handlers and the
 * activation keys). Imported lazily by the helper below so this file stays a leaf for the tests that only use fromChildControl. */
const GATED = [
  'onClick', 'onDoubleClick', 'onAuxClick', 'onMouseUp', 'onPointerUp', 'onChange', 'onInput', 'onBeforeInput', 'onPaste', 'onCut', 'onDrop', 'onSubmit',
  'onKeyDown', 'onKeyUp',
] as const

type AnyHandler = (event: unknown) => void

/** A container that holds controls (a row, a card, a tree item) spreads the gated props of the availability hook on
 * itself. The gate would also refuse the clicks and keys of the CONTROLS inside it that bubble up. This returns the
 * same props with every gated handler wrapped: an event from a child control goes to the caller's own handler for the
 * container (what it would have run without the gate), any other event goes to the gate. */
export function shieldChildControls<P extends object>(gated: P, caller: object): P {
  const out = { ...gated } as Record<string, unknown>
  const from = gated as Record<string, unknown>
  const theirs = caller as Record<string, unknown>
  for (const name of GATED) {
    const ours = from[name]
    if (typeof ours !== 'function' || ours === theirs[name]) continue
    out[name] = (event: unknown) => {
      if (fromChildControl(event as EventLike)) (theirs[name] as AnyHandler | undefined)?.(event)
      else (ours as AnyHandler)(event)
    }
  }
  return out as P
}
