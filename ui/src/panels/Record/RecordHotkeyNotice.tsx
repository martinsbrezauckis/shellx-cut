import { useState } from 'react'
import { disableGnomeRecordHotkey, enableGnomeRecordHotkey, getRecordHotkeyCapability, type RecordHotkeyCapability } from '../../lib/tauri'
import { safeSystemText } from '../../lib/safeSystemText'
import { FOCUSED_F9_FACT, recordHotkeyPendingNote, recordHotkeyProblem, type RecordHotkeyProblem } from '../../lib/recordHotkeyProblem'
import { Switch } from '../../ds/controls'
import { Notice } from '../../ds/feedback'

/** One problem of the record key in plain words: what went wrong, what to do next, and that F9 still works in the window.
 * A cause the page does not know keeps the system's short text as a quiet detail. */
function HotkeyProblem({ problem, tone, place }: { problem: RecordHotkeyProblem; tone: 'error' | 'warning'; place: 'page' | 'switch' }) {
  return (
    <Notice tone={tone} className="rec__hint" data-cut-rec-hotkey-notice={place === 'page' ? true : undefined} data-cut-rec-global-key-problem={place === 'switch' ? true : undefined} data-cut-rec-hotkey-problem-cause={problem.cause}>
      {problem.cause} {problem.next_step} {FOCUSED_F9_FACT}
      {problem.detail ? <small className="rec__hotkey-detail" data-cut-rec-hotkey-detail> The system said: {safeSystemText(problem.detail)}.</small> : null}
    </Notice>
  )
}

/** A global F9 the desktop shell could not take (another program holds F9, on Windows, macOS or a Linux without the GNOME switch).
 * The GNOME switch draws its own problem next to itself, so this notice stays out of its way. */
export function RecordHotkeyNotice({ capability }: { capability: RecordHotkeyCapability | null }) {
  if (capability?.backend === 'gnome_custom_keybinding' && capability.can_enable) return null
  const problem = recordHotkeyProblem(capability)
  if (!problem) return null
  return <HotkeyProblem problem={problem} tone="warning" place="page" />
}

export function recordHotkeyScopeLabel(capability: RecordHotkeyCapability | null): string {
  if (capability?.scope === 'global') return 'Global F9 registered'
  if (capability?.state === 'unavailable') return 'Global F9 could not be registered; F9 works while Cut is focused'
  return 'F9 works while Cut is focused'
}

/**
 * On GNOME the record key works in every app only after the person switches it on once; the shell can do
 * that. Drawn only where the shell says it can change the setting (`can_enable`); nowhere else.
 */
export function RecordHotkeyControl({ capability, onCapability }: {
  capability: RecordHotkeyCapability | null
  onCapability: (next: RecordHotkeyCapability) => void
}) {
  const [busy, setBusy] = useState(false)
  // True after a switch press the shell refused: the red tone belongs to what the person just tried; a standing problem is a warning.
  const [attemptFailed, setAttemptFailed] = useState(false)
  if (capability?.backend !== 'gnome_custom_keybinding' || !capability.can_enable) return null
  const change = async (on: boolean) => {
    setBusy(true)
    setAttemptFailed(false)
    try {
      const next = await (on ? enableGnomeRecordHotkey() : disableGnomeRecordHotkey())
      if (next) onCapability(next)
      else {
        // The shell refused (its command answered with an error) and has already published why: read what it published.
        setAttemptFailed(true)
        const latest = await getRecordHotkeyCapability()
        if (latest) onCapability(latest)
      }
    } finally { setBusy(false) }
  }
  const problem = recordHotkeyProblem(capability)
    ?? (attemptFailed ? { cause: 'The key setting could not be changed.', next_step: 'Try again.', detail: null } : null)
  const pending = recordHotkeyPendingNote(capability)
  return (
    <div className="rec__hotkey-control" data-cut-rec-global-key>
      <Switch
        data-cut-action="record-global-key"
        label="Record key works in every app"
        hint="Press F9 to start or stop even when another app is in front. Uses GNOME's key settings."
        showState
        checked={capability.enabled}
        busy={busy ? 'quiet' : undefined}
        onChange={(event) => { void change(event.target.checked) }}
      />
      {problem && !busy
        ? <HotkeyProblem problem={problem} tone={attemptFailed ? 'error' : 'warning'} place="switch" />
        : null}
      {pending && !problem && !busy ? <Notice tone="info" className="rec__hint" data-cut-rec-global-key-pending>{pending}</Notice> : null}
    </div>
  )
}
