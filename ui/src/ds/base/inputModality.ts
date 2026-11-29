// Was the last thing the person did a key press or a pointer press? A text field
// matches :focus-visible even when it is clicked, so the tooltip asks this
// instead: a tooltip opens at once on KEYBOARD focus only. Listeners are added
// once, on first use, in the capture phase (nothing is stopped or changed).

let last: 'keyboard' | 'pointer' = 'pointer'
let installed = false

export function watchInputModality(): void {
  if (installed || typeof document === 'undefined' || typeof document.addEventListener !== 'function') return
  installed = true
  document.addEventListener('keydown', (event) => {
    if (!event.metaKey && !event.ctrlKey && !event.altKey) last = 'keyboard'
  }, true)
  document.addEventListener('pointerdown', () => { last = 'pointer' }, true)
}

export function lastInputWasKeyboard(): boolean {
  return last === 'keyboard'
}
