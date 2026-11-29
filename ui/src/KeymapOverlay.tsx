// KeymapOverlay.tsx — the `?` keyboard shortcuts list (a shared Dialog).
// Role: self-contained — listens for `?` globally (ignored while typing in
// form fields), draws the table with an area name per row, closes on Esc, the
// visible Close, a press outside, or `?` again. Pure view: no verbs, no state
// mutation. Words are plain: what the key does, never the engine's verb name.
// Callers: App.tsx (mounted once). Deps: the shared Dialog + keymap.css.

import { useEffect, useState } from 'react'
import { FIXED_KEY_ACTIONS, KEY_ACTIONS, displayBinding, getBinding, isRemapped } from './lib/keymap'
import { Dialog } from './ds/overlays'
import { isEditableTarget } from './lib/dom'
import './keymap.css'

/** REMAPPABLE actions: rows DERIVED live from lib/keymap.ts — the single
 *  source of truth, so a remap in Settings shows here instantly and the old
 *  hand-mirrored-list drift hazard is gone for these. */
function liveRows(): Array<[scope: string, keys: string[], action: string]> {
  return KEY_ACTIONS.map((a) => [
    a.group,
    [getBinding(a.id) + (isRemapped(a.id) ? ' (remapped)' : '')],
    a.label,
  ])
}

/** The FIXED map — scope · keys · action (conventions, not preferences).
 *  Remappable actions live in liveRows() above; keep them out of here. */
const ROWS: Array<[scope: string, keys: string[], action: string]> = [
  ['global', ['←', '→'], 'nudge playhead −/+1 frame'],
  ['global', ['Shift+←', 'Shift+→'], 'nudge −/+10 frames'],
  ['global', ['Home', 'End'], 'playhead to start / end'],
  ['global', ['+', '−', 'Ctrl/Cmd+=', 'Ctrl/Cmd+−'], 'timeline zoom in / out (anchor playhead)'],
  ['global', ['Shift+Z'], 'fit the whole timeline to the window'],
  ['global', ['Ctrl/Cmd+B'], 'Split the clip at the playhead (a second key for Split)'],
  ['global', ['Del'], 'Delete the selected clip and close the gap'],
  ['global', ['Alt+Del', 'Shift+Del'], 'Delete the selected clip and leave a gap'],
  ['global', ['Ctrl/Cmd+click'], 'add / remove a clip from the selection'],
  ['global', ['drag empty lane', 'Shift+drag'], 'marquee select the clips inside the rectangle / add them to the selection'],
  ['global', ['drag a clip'], 'Move it as Overwrite: it replaces what is under it, nothing else moves'],
  ['global', ['Alt+drag a clip'], 'Move it as Insert: it pushes everything after it to the right'],
  ['global', ['Ctrl/Cmd+A'], 'select all clips (then delete / speed / grade as one)'],
  ['global', ['Ctrl/Cmd+T'], 'Add the default transition (a half-second dissolve) at the selected or nearest cut'],
  ['global', ['Ctrl/Cmd+Alt+V'], 'Paste the copied clip\'s settings onto the selected clips (opens a choice)'],
  ['global', ['Alt+←', 'Alt+→'], 'Slip the selected clip by 1 frame (Shift+Alt: 10 frames): the picture moves, the clip stays in place'],
  ['global', ['Ctrl/Cmd+Z'], 'Undo the last edit'],
  ['global', ['Ctrl/Cmd+Shift+Z', 'Ctrl/Cmd+Y'], 'Redo the edit you undid'],
  ['global', ['Ctrl/Cmd+S'], 'Save the project'],
  ['global', ['R'], 'Go to the Edit history panel'],
  ['global', ['\\'], 'Show or hide the tools and history rail'],
  ['rail', ['j', 'k'], 'Move down or up the edit list'],
  ['rail', ['x'], 'Undo the selected edit'],
  ['rail', ['Enter'], 'Go to where the selected edit happened'],
  ['any', ['Esc'], 'Clear the selection, leave the rail, or close what is open'],
  ['any', ['?'], 'Open or close this list'],
]

function fixedRows(): Array<[scope: string, keys: string[], action: string]> {
  return FIXED_KEY_ACTIONS.map((action) => [
    action.group,
    [displayBinding(action.binding)],
    action.group === 'recording' ? `${action.label} (works in other apps too)` : action.label,
  ])
}

/** What the person reads for a scope: an area of the app, not a code name. */
const AREA: Record<string, string> = { global: 'Everywhere', any: 'Everywhere', rail: 'Edit history' }
const areaOf = (scope: string): string => AREA[scope] ?? `${scope.slice(0, 1).toUpperCase()}${scope.slice(1)}`

export default function KeymapOverlay() {
  const [open, setOpen] = useState(false)
  const close = () => setOpen(false)

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isEditableTarget(e.target)) return
      if (e.key === '?' && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault()
        setOpen((o) => !o)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  if (!open) return null
  return (
    <Dialog
      size="md"
      title="Keyboard shortcuts"
      description="Change a key in Settings > Keyboard. Keys marked (remapped) are yours."
      onClose={close}
      closeProps={{ 'data-cut-shortcuts-close': '' }}
      data-cut-keymap=""
    >
      <div className="km__rows">
        {[...liveRows(), ...fixedRows(), ...ROWS].map(([scope, keys, action], i) => (
          <div className="km__row" key={i}>
            <span className={`km__scope km__scope--${scope}`}>{areaOf(scope)}</span>
            <span className="km__keys">
              {keys.map((k) => (
                <kbd key={k} className="ds-kbd">{k}</kbd>
              ))}
            </span>
            <span className="km__action">{action}</span>
          </div>
        ))}
      </div>
    </Dialog>
  )
}
