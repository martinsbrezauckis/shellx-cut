// The pure part of the Keybinding field: turning a key press into the chord string the
// app stores ("Ctrl+Shift+S"), and splitting a chord into key caps. The default
// `chordFromEvent` writes the SAME strings as lib/keymap.ts `bindingFromEvent` (the
// keymap editor passes that function as `fromEvent` and keeps its exact rules); this copy
// exists because the shared layer may not import the screens' libraries.
// No React, no DOM.

export interface KeyLike {
  key: string
  code?: string
  ctrlKey: boolean
  metaKey: boolean
  altKey: boolean
  shiftKey: boolean
}

const MODIFIER_KEYS = ['Control', 'Alt', 'Shift', 'Meta']
/** Keys the field keeps for itself while capturing: they cancel, confirm or move focus. */
const RESERVED_KEYS = ['Escape', 'Tab', 'Enter']

function keyName(e: KeyLike): string {
  // macOS Option changes the character reported by `key` (Option+1 is often an inverted exclamation mark):
  // use the physical key when the character is not ASCII alphanumeric.
  if (e.altKey && !/^[A-Za-z0-9]$/.test(e.key) && e.code) {
    const digit = /^Digit([0-9])$/.exec(e.code)
    if (digit) return digit[1]
    const letter = /^Key([A-Z])$/.exec(e.code)
    if (letter) return letter[1]
  }
  return e.key === ' ' ? 'Space' : e.key.length === 1 ? e.key.toUpperCase() : e.key
}

/** The chord of a key press, or null for a lone modifier or a reserved key. Order of modifiers: Ctrl (Cmd too), Alt, Shift. */
export function chordFromEvent(e: KeyLike): string | null {
  if (MODIFIER_KEYS.includes(e.key) || RESERVED_KEYS.includes(e.key)) return null
  const name = keyName(e)
  const mods: string[] = []
  if (e.ctrlKey || e.metaKey) mods.push('Ctrl')
  if (e.altKey) mods.push('Alt')
  if (e.shiftKey && (e.key.length > 1 || e.ctrlKey || e.metaKey || e.altKey)) mods.push('Shift')
  return mods.length ? `${mods.join('+')}+${name}` : name
}

/** "Ctrl+Shift+S" -> ["Ctrl", "Shift", "S"]; a plus key ("Ctrl++") stays one cap. */
export function splitChord(chord: string): string[] {
  if (!chord) return []
  const parts: string[] = []
  let rest = chord
  for (;;) {
    const match = /^(Ctrl|Alt|Shift|Meta|Cmd)\+(.+)$/.exec(rest)
    if (!match) break
    parts.push(match[1])
    rest = match[2]
  }
  parts.push(rest)
  return parts
}

export interface CaptureOwner { id: string; label: string }

export interface CaptureRules<C extends CaptureOwner = CaptureOwner, E extends KeyLike = KeyLike> {
  /** The site's chord writer (the field's `fromEvent`). */
  fromEvent: (event: E) => string | null
  findConflicts?: (chord: string) => readonly C[]
  conflictMode?: 'replace' | 'refuse'
  hasOnClear: boolean
  hasOnCancel: boolean
  hasOnReject: boolean
}

/** What one key press means while the field is capturing. Pure, so every default and every caller's choice is tested without a browser. */
export type CaptureDecision<C extends CaptureOwner = CaptureOwner> =
  /** Tab with `onCancel`: the capture ends, the focus is allowed to move (the event is not stopped). */
  | { kind: 'leave' }
  | { kind: 'cancel' }
  | { kind: 'clear' }
  /** `fromEvent` turned the key down and the caller wants to hear about it (not a lone modifier). */
  | { kind: 'reject'; key: string }
  /** Nothing to do (a lone modifier, a reserved key nobody listens to): the capture stays armed. */
  | { kind: 'ignore' }
  /** conflictMode 'refuse': the chord is taken, the capture stays armed. */
  | { kind: 'refuse'; chord: string; conflicts: readonly C[] }
  /** conflictMode 'replace': the Replace / Cancel state. */
  | { kind: 'conflict'; chord: string; conflicts: readonly C[] }
  | { kind: 'take'; chord: string }

const LONE_MODIFIERS = ['Control', 'Alt', 'Shift', 'Meta']

export function decideCapture<C extends CaptureOwner, E extends KeyLike>(event: E, rules: CaptureRules<C, E>): CaptureDecision<C> {
  if (event.key === 'Tab' && rules.hasOnCancel) return { kind: 'leave' }
  if (event.key === 'Escape') return { kind: 'cancel' }
  if (rules.hasOnClear && (event.key === 'Backspace' || event.key === 'Delete')) return { kind: 'clear' }
  const chord = rules.fromEvent(event)
  if (!chord) return rules.hasOnReject && !LONE_MODIFIERS.includes(event.key) ? { kind: 'reject', key: event.key } : { kind: 'ignore' }
  const conflicts = rules.findConflicts?.(chord) ?? []
  if (conflicts.length === 0) return { kind: 'take', chord }
  return rules.conflictMode === 'refuse' ? { kind: 'refuse', chord, conflicts } : { kind: 'conflict', chord, conflicts }
}
