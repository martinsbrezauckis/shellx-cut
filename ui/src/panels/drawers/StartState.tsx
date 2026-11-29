// The empty place of a drawer or a left-panel surface (GREYING.md section 4): when the thing the
// place works on is missing, ONE sentence from the rule and the starting action stand in place of
// the controls: the place's AvailabilityGroup (blocked="replace") draws an EmptyState from `renderEmpty`,
// and this file names the step each rule offers.
import type { GreyAnswer } from '../../lib/availability/types'
import { OPEN_SURFACE_EVENT } from '../../ds/base'

/** The steps the places know how to run (the rule names the label; the place runs it). */
export const START_STEPS: Record<string, { label: string; run: () => void }> = {
  'project.none': { label: 'Open Projects', run: () => openSurface('projects') },
  'project.no-media': { label: 'Import media', run: () => document.dispatchEvent(new CustomEvent('cut:open-import')) },
  'transcript.none': { label: 'Open Transcript', run: () => openSurface('transcript') },
  'captions.not-installed': { label: 'Install captions', run: () => openSurface('settings-ai-transcription') },
  'drawers.no-music': { label: 'Import audio', run: () => document.dispatchEvent(new CustomEvent('cut:open-import')) },
}

export function openSurface(id: string): void {
  document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id } }))
}

/** The starting action of a rule's Empty state: its label and what it does. A place draws it as its own Button
 * with its own literal data-cut-action (inside `renderEmpty` of its group). `steps` overrides or adds a rule's step. */
export function stepFor(answer: GreyAnswer, steps: Record<string, () => void> = {}): { label: string; run: () => void } | null {
  const known: { label: string; run: () => void } | undefined = START_STEPS[answer.rule]
  const run: (() => void) | undefined = steps[answer.rule] ?? known?.run
  const label = answer.next?.label ?? known?.label
  return run !== undefined && label ? { label, run } : null
}
