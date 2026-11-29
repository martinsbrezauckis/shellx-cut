// What a person needs to read when the global record key (F9) could not be switched on or stopped working.
// The desktop shell reports a capability (state, can_enable, reason); its `reason` is a system sentence ("XDG_RUNTIME_DIR is
// required...", "another ShellX Cut instance owns Global F9: ..."). This file maps the KNOWN causes to plain words and a next step;
// an unknown cause gets one generic sentence and keeps the short system text as `detail`. The same words go to the page and to
// the agent (`ui.state` record_hotkey.problem), so both read one story. Pure: no React, no shell calls.
import { safeSystemText } from './safeSystemText'
import type { RecordHotkeyCapability } from './tauri'

export interface RecordHotkeyProblem {
  /** What went wrong, in plain words. */
  cause: string
  /** What to do next. */
  next_step: string
  /** The short system text behind it, cleaned by `safeSystemText` (no control characters, at most 160 characters, home paths cut to their last part), for a person who wants it or a bug report; null when the cause is known. */
  detail: string | null
}

/** True while the focused-window F9 is the only F9 there is: said next to every problem, never dropped. */
export const FOCUSED_F9_FACT = 'F9 still works while the ShellX Cut window is focused.'

/** The shell marks a failure only by the wording of its reason (no flag): these are its failure openings, a benign "disabled" has none. */
const GNOME_FAILURE = /^Global F9 (is unavailable|callback stopped|could not be configured at startup)|could not be removed/i

function shortDetail(reason: string): string {
  return reason
    .replace(/\s*F9 still works while ShellX Cut is focused\.?/gi, '')
    .replace(/\s*Enable global F9 again to retry\.?/gi, '')
    .replace(/^Global F9 (is unavailable|callback stopped|could not be configured at startup)[:\s]*\(?/i, '')
    .replace(/\)\.?\s*$/, '')
    .trim().replace(/\.$/, '')
}

function mapCause(reason: string, native: boolean): Omit<RecordHotkeyProblem, 'detail'> & { known: boolean } {
  if (/XDG_RUNTIME_DIR|runtime (dir|folder)/i.test(reason)) return {
    known: true, cause: "ShellX Cut could not find your desktop session's runtime folder, which the shortcut needs.",
    next_step: 'Sign out and back in to your desktop session, then switch it on again.',
  }
  if (/another ShellX Cut instance owns/i.test(reason)) return {
    known: true, cause: 'Another ShellX Cut window already owns the F9 key.',
    next_step: 'Close the other ShellX Cut window, then switch it on again.',
  }
  if (/already assigned in GNOME/i.test(reason)) return {
    known: true, cause: 'F9 is already assigned to another shortcut in GNOME.',
    next_step: "Remove or change that shortcut in GNOME's keyboard settings, then switch it on again.",
  }
  if (/requires a GNOME desktop/i.test(reason)) return {
    known: true, cause: 'The record key in every app needs a GNOME desktop session.',
    next_step: 'Use the buttons on this page, or F9 in this window.',
  }
  if (/did not (preserve|remove)|could not be removed|permission|refused/i.test(reason)) return {
    known: true, cause: 'GNOME did not accept the change to its keyboard settings.',
    next_step: 'Try again. If it keeps failing, set the shortcut in GNOME\'s keyboard settings yourself.',
  }
  if (native) return {
    known: true, cause: 'Another program already uses F9.',
    next_step: 'Close that program or change its shortcut, then restart ShellX Cut.',
  }
  return { known: false, cause: 'The record key could not be switched on.', next_step: 'Try again. If it keeps failing, restart ShellX Cut.' }
}

/** The problem the capability reports, or null when it reports none (a plain "off", "configured", "observed" or "registered"). */
export function recordHotkeyProblem(capability: RecordHotkeyCapability | null | undefined): RecordHotkeyProblem | null {
  if (!capability || !capability.reason) return null
  const native = capability.state === 'unavailable'
  const gnomeFailure = capability.backend === 'gnome_custom_keybinding' && GNOME_FAILURE.test(capability.reason)
  if (!native && !gnomeFailure) return null
  const mapped = mapCause(capability.reason, native)
  return { cause: mapped.cause, next_step: mapped.next_step, detail: mapped.known ? null : safeSystemText(shortDetail(capability.reason)) || null }
}

/** The one line shown after a successful switch-on that is not global yet (the shell says "configured"). */
export function recordHotkeyPendingNote(capability: RecordHotkeyCapability | null | undefined): string | null {
  return capability?.state === 'configured' && capability.enabled
    ? 'Switched on. It becomes global after ShellX Cut sees the first F9 press from another app.'
    : null
}
