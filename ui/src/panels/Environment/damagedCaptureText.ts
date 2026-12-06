// The Capture health row's words for recordings whose recovery record is
// damaged: a damaged state, or a log that failed a check (the engine's one
// fixed sentence is shown, never the log's own text).

import type { CaptureRecoveryItem } from '../../lib/clientResults'

const plural = (count: number) => (count === 1 ? '' : 's')

// Person-facing words; the snake-case states stay in the engine contract.
const damagedStates = ['corrupt', 'torn_journal', 'quarantined'] as const
const damagedWords: Record<typeof damagedStates[number], string> = {
  corrupt: 'its recovery record cannot be read',
  torn_journal: 'its recovery record was cut off',
  quarantined: 'a damaged part was set aside',
}

export function damagedCaptureText(
  captures: CaptureRecoveryItem[],
): { summary: string; detail: string; canRecover: boolean } | null {
  // A log that failed a check is damage whatever state or receipt the row carries.
  const damaged = captures.filter((capture) =>
    damagedStates.includes(capture.state as typeof damagedStates[number]) || capture.journal_problem !== undefined)
  if (damaged.length === 0) return null
  const found = damagedStates.filter((state) =>
    damaged.some((capture) => capture.state === state && capture.journal_problem === undefined))
  const notice = damaged.find((capture) => capture.journal_problem !== undefined)?.journal_problem?.notice
  const canRecover = damaged.some((capture) => capture.recoverable !== false)
  const words = found.length > 0
    ? `For ${damaged.length === 1 ? 'this recording' : 'these recordings'}, ${found.map((state) => damagedWords[state]).join('; ')}.`
    : ''
  const next = !canRecover ? ' The recording files are kept.'
    : damaged.every((capture) => capture.recoverable !== false)
      ? ' What could be read can still be added to the timeline.'
      : ' The recoverable recordings can be added to the timeline.'
  return {
    summary: `${damaged.length} recording${plural(damaged.length)} could not be fully recovered.`,
    detail: [words, notice ?? ''].filter(Boolean).join(' ') + next,
    canRecover,
  }
}
