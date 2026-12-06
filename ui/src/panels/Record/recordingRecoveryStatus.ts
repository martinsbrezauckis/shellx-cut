// What the Record panel says about the project's recordings, from the
// engine's recovery status. A recording whose log failed a check is never
// "clear", whatever its receipt claims: the engine's one fixed sentence is shown.

export interface RecordingRecoveryRow {
  capture_id: string
  state: 'complete' | 'recovered' | 'quarantined' | 'interrupted' | 'owner_ambiguous' | 'torn_journal' | 'corrupt'
  receipt?: { state?: string; recovered_segments?: number; lost_tail_ms?: number | null } | null
  journal_problem?: { notice?: unknown } | null
}

export interface RecordingRecoveryState {
  state: 'unavailable' | 'checking' | 'clear' | 'attention' | 'error'
  message: string
}

function journalNotice(row: RecordingRecoveryRow): string | null {
  const notice = row.journal_problem?.notice
  return typeof notice === 'string' && notice.trim().length > 0 && notice.length <= 400 ? notice.trim() : null
}

export function recoveryMessage(captures: RecordingRecoveryRow[]): RecordingRecoveryState {
  const attention = captures.find((capture) => capture.state !== 'complete' || journalNotice(capture) !== null)
  if (!attention) return { state: 'clear', message: 'No interrupted recordings are reported for this project.' }
  const notice = journalNotice(attention)
  if (notice) {
    return {
      state: 'attention',
      message: `${notice} Use Recover recordings in Settings > Health & recovery to add what could be read.`,
    }
  }
  if (attention.state === 'recovered') {
    const segments = attention.receipt?.recovered_segments
    return {
      state: 'attention',
      message: `A prior recording was recovered${typeof segments === 'number' ? ` (${segments} saved segment${segments === 1 ? '' : 's'})` : ''}. Add it to the timeline with Recover recordings in Settings > Health & recovery.`,
    }
  }
  const damaged = attention.state === 'corrupt' || attention.state === 'torn_journal' || attention.state === 'quarantined'
  return {
    state: 'attention',
    message: damaged
      ? 'A prior recording could not be fully recovered. Use Recover recordings in Settings > Health & recovery to add what could be read.'
      : 'A prior recording was interrupted. Use Recover recordings in Settings > Health & recovery to add what was saved to the timeline.',
  }
}
