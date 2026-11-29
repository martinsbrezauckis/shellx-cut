/** Elements that take the typing keys although they are not an <input>: Cut's own list control (a button with role
 * combobox: type-ahead) and the fields that capture a key or arrows (the key binding field, a slider's thumb, the
 * position pad), which the shared components mark `data-ds-editable`. */
const OWN_EDITABLE = '[role="combobox"], [data-ds-editable]'

/** Cut's own list control or one of its capture fields (not a native text field). */
export function isOwnEditableTarget(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && target.closest(OWN_EDITABLE) !== null
}

/** True when the key is meant for what has the focus and not for an editor shortcut: a text field, a native list, a
 * rich-text area, Cut's own list control or one of its capture fields. The ONE test every shortcut guard uses. */
export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return (
    target.tagName === 'INPUT' ||
    target.tagName === 'SELECT' ||
    target.tagName === 'TEXTAREA' ||
    target.isContentEditable ||
    isOwnEditableTarget(target)
  )
}

/** True while a modal/drawer using the shared blocking-overlay contract is open. */
export function isBlockingOverlayActive(): boolean {
  return Number(document.documentElement.dataset.cutBlockingOverlay ?? 0) > 0
}

/** Common gate for editor-wide shortcuts. Overlay-local handlers remain active. A text field keeps every key (its own
 * undo, select all); Cut's own list control and capture fields keep the typing keys, letters, Space, Delete and the
 * arrows, but a Ctrl or Cmd chord still reaches the editor (Ctrl+S saves, Ctrl+Z undoes: a button has no text to undo). */
export function shouldIgnoreGlobalShortcut(event: KeyboardEvent): boolean {
  if (event.defaultPrevented || event.isComposing || isBlockingOverlayActive()) return true
  if (!isEditableTarget(event.target)) return false
  const chord = event.ctrlKey || event.metaKey
  const textField = event.target instanceof HTMLElement && (event.target.tagName === 'INPUT' || event.target.tagName === 'SELECT' || event.target.tagName === 'TEXTAREA' || event.target.isContentEditable)
  return !(chord && !textField)
}
