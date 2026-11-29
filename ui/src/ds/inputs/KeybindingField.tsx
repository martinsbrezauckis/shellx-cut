// Keybinding field (design 8.3 "Keybinding field"): capture a shortcut in the keymap
// editor. Idle shows the current chord as key caps (or `emptyLabel`); a click, Enter or
// Space starts CAPTURE ("Press the keys"); the next chord is taken, Escape cancels, and
// Backspace or Delete clears (when the site gives `onClear`). While capturing, the field
// owns the keyboard: every key press is stopped before the app's shortcuts see it.
// A chord another command already owns (the site's `findConflicts`) puts the field in
// the CONFLICT state: it names the owners and offers Replace and Cancel, instead of saving.
//
// A caller with its own rules (the shortcut editor of Settings) can take three decisions out of the field, none of which changes
// the default behaviour above:
//   onCancel(reason)   the capture ended with no new chord: 'escape' (Escape), 'tab' (Tab: with onCancel the focus moves on, as in
//                      a form; without it Tab is ignored while capturing) or 'blur' (the focus left the field). A click on the
//                      armed field ends the capture silently.
//   onReject(key)      the key was not a chord (`fromEvent` returned null: Enter, a reserved key) so the caller can say why;
//                      a lone modifier key is not reported (it is the start of a chord). The capture stays armed.
//   conflictMode       'replace' (default) = the Replace / Cancel state above; 'refuse' = a taken chord calls
//                      onConflict(chord, conflicts), the capture STAYS armed and nothing is taken from the other command.
//
// The chord is a string ("Ctrl+Shift+S"). `fromEvent` turns a key press into one; the
// default writes the same strings as the app's keymap (keybindModel.ts), and the keymap
// editor passes its own function to keep every rule. `format` writes a chord for display
// ("Ctrl/Cmd+S"). A live region announces the captured chord and a conflict.

import { useCallback, useEffect, useRef, useState, type ButtonHTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, useControlAvailability, useStableId, type ReasonNext } from '../base'
import { Button } from '../controls'
import { chordFromEvent, decideCapture, splitChord } from './keybindModel'

export interface KeybindingConflict { id: string; label: string }

export interface KeybindingFieldProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'value' | 'onChange' | 'children'> {
  ref?: Ref<HTMLButtonElement>
  /** The current chord; empty = not set. */
  value: string
  /** A new chord was captured (and had no conflict, or Replace was chosen). */
  onChange: (chord: string) => void
  /** Backspace or Delete while capturing clears the binding. Without it those keys are ordinary chords. */
  onClear?: () => void
  /** The commands that already use `chord`; non-empty puts the field in the conflict state (or refuses it: see conflictMode). */
  findConflicts?: (chord: string) => readonly KeybindingConflict[]
  /** 'replace' (default): a taken chord opens Replace / Cancel. 'refuse': the chord is refused, the capture stays armed, the caller says why in onConflict. */
  conflictMode?: 'replace' | 'refuse'
  /** conflictMode 'refuse': the chord that was refused and the commands that own it. */
  onConflict?: (chord: string, conflicts: readonly KeybindingConflict[]) => void
  /** The capture ended without a new chord (see the header). */
  onCancel?: (reason: 'escape' | 'tab' | 'blur') => void
  /** A key that `fromEvent` turned down (Enter, a reserved key): `key` is the key's name. The capture stays armed. */
  onReject?: (key: string) => void
  fromEvent?: (event: KeyboardEvent) => string | null
  format?: (chord: string) => string
  /** Text of the idle state with no chord. Default "Not set". */
  emptyLabel?: string
  /** Text while waiting for the keys. Default "Press the keys…". */
  capturePrompt?: string
  /** The conflict sentence ("Used by Split"): the site's words. Default: the owners' names. */
  conflictText?: (conflicts: readonly KeybindingConflict[]) => string
  replaceLabel?: string
  cancelLabel?: string
  size?: 'sm' | 'md'
  /** Props for the Replace and Cancel buttons of the conflict state. */
  replaceProps?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'children'>
  cancelProps?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'children'>
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
  /** Extra content after the caps (a "Changed" badge). */
  children?: ReactNode
}

type Phase = { name: 'idle' } | { name: 'capture' } | { name: 'conflict'; chord: string; conflicts: readonly KeybindingConflict[] }

export function KeybindingField({
  ref, value, onChange, onClear, findConflicts, conflictMode = 'replace', onConflict, onCancel, onReject, fromEvent = chordFromEvent, format = (chord) => chord, emptyLabel = 'Not set',
  capturePrompt = 'Press the keys…', conflictText, replaceLabel = 'Replace', cancelLabel = 'Cancel', replaceProps, cancelProps, size = 'sm', availability, reasonPlace, onNext,
  className, children, onKeyDown, onBlur, ...rest
}: KeybindingFieldProps) {
  const [phase, setPhase] = useState<Phase>({ name: 'idle' })
  const [announce, setAnnounce] = useState('')
  const liveId = useStableId('ds-keybind-live')
  const latest = useRef({ phase, value, onChange, onClear, findConflicts, conflictMode, onConflict, onCancel, onReject, fromEvent, format })
  latest.current = { phase, value, onChange, onClear, findConflicts, conflictMode, onConflict, onCancel, onReject, fromEvent, format }
  const buttonEl = useRef<HTMLButtonElement | null>(null)

  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? 'tooltip', onNext },
    {
      ...rest,
      ref: (element: HTMLButtonElement | null) => {
        buttonEl.current = element
        if (typeof ref === 'function') ref(element)
        else if (ref) ref.current = element
      },
      type: 'button' as const,
      'aria-describedby': mergeIds(rest['aria-describedby'], phase.name === 'idle' ? undefined : liveId),
      'aria-pressed': phase.name === 'capture' || undefined,
      onBlur: (event: React.FocusEvent<HTMLButtonElement>) => {
        onBlur?.(event)
        // Leaving the field cancels a capture (but not the Replace and Cancel buttons of a conflict).
        const next = event.relatedTarget
        if (latest.current.phase.name === 'capture' && !(next instanceof Node && event.currentTarget.parentElement?.contains(next))) {
          latest.current.phase = { name: 'idle' } // at once: a Tab that already reported itself must not report again
          setPhase({ name: 'idle' })
          latest.current.onCancel?.('blur')
        }
      },
      // On macOS WebKit (Safari, the Tauri window) a mouse press does not focus a button, so a capture armed by a click had no focus to lose
      // and a press outside never ended it (the blur above never came). Focus the button on the press, and keep the press's own default
      // action (which would move the focus away again) from running; the click then arms the capture as before.
      onMouseDown: (event: React.MouseEvent<HTMLButtonElement>) => {
        rest.onMouseDown?.(event)
        if (event.defaultPrevented || event.button !== 0) return
        event.preventDefault()
        event.currentTarget.focus({ preventScroll: true })
      },
      onClick: (event: React.MouseEvent<HTMLButtonElement>) => {
        rest.onClick?.(event)
        if (event.defaultPrevented) return
        setAnnounce('')
        setPhase((current) => (current.name === 'capture' ? { name: 'idle' } : { name: 'capture' }))
      },
      onKeyDown: (event: ReactKeyboardEvent<HTMLButtonElement>) => { onKeyDown?.(event) },
    },
  )

  // While capturing, the field owns the keyboard (capture phase: the app's shortcuts never see these keys).
  const capturing = phase.name === 'capture'
  useEffect(() => {
    if (!capturing) return
    const onPress = (event: PointerEvent) => {
      if (event.button !== 0 || latest.current.phase.name !== 'capture') return
      const target = event.target
      if (!(target instanceof Node) || buttonEl.current?.parentElement?.contains(target)) return
      latest.current.phase = { name: 'idle' }
      setPhase({ name: 'idle' })
      latest.current.onCancel?.('blur')
    }
    document.addEventListener('pointerdown', onPress, true)
    return () => document.removeEventListener('pointerdown', onPress, true)
  }, [capturing])

  useEffect(() => {
    if (!capturing) return
    const onKey = (event: KeyboardEvent) => {
      if (event.isComposing) return
      const state = latest.current
      const decision = decideCapture(event, {
        fromEvent: state.fromEvent, findConflicts: state.findConflicts, conflictMode: state.conflictMode,
        hasOnClear: Boolean(state.onClear), hasOnCancel: Boolean(state.onCancel), hasOnReject: Boolean(state.onReject),
      })
      if (decision.kind === 'leave') {
        // The caller wants Tab to leave the field: end the capture, let the browser move the focus (no blur report on top of this one).
        latest.current.phase = { name: 'idle' }
        setPhase({ name: 'idle' })
        setAnnounce('')
        state.onCancel?.('tab')
        return
      }
      event.preventDefault()
      event.stopImmediatePropagation()
      const say = (chord: string, conflicts: readonly KeybindingConflict[]) => `${state.format(chord)} ${conflictText ? conflictText(conflicts) : conflicts.map((c) => c.label).join(', ')}`
      switch (decision.kind) {
        case 'cancel': setPhase({ name: 'idle' }); setAnnounce(''); state.onCancel?.('escape'); return
        case 'clear': setPhase({ name: 'idle' }); state.onClear?.(); setAnnounce(''); return
        case 'reject': state.onReject?.(decision.key); return
        case 'ignore': return
        case 'refuse':
          // Refused: the capture stays armed and nothing is taken from the other command.
          setAnnounce(say(decision.chord, decision.conflicts))
          state.onConflict?.(decision.chord, decision.conflicts)
          return
        case 'conflict':
          setPhase({ name: 'conflict', chord: decision.chord, conflicts: decision.conflicts })
          setAnnounce(say(decision.chord, decision.conflicts))
          return
        case 'take':
          setPhase({ name: 'idle' })
          setAnnounce(state.format(decision.chord))
          state.onChange(decision.chord)
          buttonEl.current?.focus({ preventScroll: true })
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [capturing, conflictText])

  const replace = useCallback(() => {
    const state = latest.current
    if (state.phase.name !== 'conflict') return
    const { chord } = state.phase
    setPhase({ name: 'idle' })
    setAnnounce(state.format(chord))
    state.onChange(chord)
    buttonEl.current?.focus({ preventScroll: true })
  }, [])
  const cancel = useCallback(() => {
    setPhase({ name: 'idle' })
    setAnnounce('')
    buttonEl.current?.focus({ preventScroll: true })
  }, [])

  const caps = splitChord(value ? format(value) : '')
  const conflict = phase.name === 'conflict' ? phase : null
  return (
    <span className={cx('ds-keybind-wrap', className)}>
      <button
        {...av.props}
        data-cut-keybind-state={phase.name}
        data-ds-editable=""
        className={cx('ds-keybind', `ds-keybind--${size}`, capturing && 'ds-keybind--capture', conflict && 'ds-keybind--conflict', 'ds-focusable', 'ds-greyable', 'ds-greyable--filled')}
      >
        {capturing
          ? <span className="ds-keybind__prompt">{capturePrompt}</span>
          : caps.length > 0
            ? caps.map((cap, index) => <kbd key={`${cap}-${index}`} className="ds-keybind__cap">{cap}</kbd>)
            : <span className="ds-keybind__empty">{emptyLabel}</span>}
        {children}
      </button>
      {conflict ? (
        <span className="ds-keybind__conflict" role="group">
          <span className="ds-keybind__conflict-text">{conflictText ? conflictText(conflict.conflicts) : conflict.conflicts.map((c) => c.label).join(', ')}</span>
          <Button size="sm" variant="quiet" {...replaceProps} data-cut-part="replace" onClick={replace}>{replaceLabel}</Button>
          <Button size="sm" variant="quiet" {...cancelProps} data-cut-part="cancel" onClick={cancel}>{cancelLabel}</Button>
        </span>
      ) : null}
      <span id={liveId} className="ds-sr-only" role="status" aria-live="polite">{announce}</span>
      {av.reason}{av.tooltip}
    </span>
  )
}
