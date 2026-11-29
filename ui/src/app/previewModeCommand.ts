import type { MutableRefObject } from 'react'
import type { UiObservableState } from './uiControlState'
import { waitForCommittedState } from './uiCommandCommit'
import { alreadyApplied, pageRefusals, type PageRefusal } from './uiCommandGate'


/** ui.preview {composed}: the COMPOSED switch of the preview monitor for
 * agents. The Preview panel applies it (cut:set-preview-composed, remembered
 * like the person's own switch); the answer waits for a later ui-state
 * revision whose preview.mode reports the requested mode. */
export async function handlePreviewModeCommand({
  command, before, stateRef, answer, reject,
}: {
  command: { args: Record<string, unknown> }
  before: UiObservableState
  stateRef: MutableRefObject<UiObservableState>
  answer: (requested: Record<string, unknown>, state: UiObservableState) => void
  reject: (requested: Record<string, unknown>, error: PageRefusal) => void
}): Promise<void> {
  const raw = command.args.composed
  if (typeof raw !== 'boolean') {
    reject({}, pageRefusals.previewInvalid())
    return
  }
  const requested = { composed: raw }
  const mode = raw ? 'composed' : 'live'
  if (!before.preview?.mode) {
    reject(requested, pageRefusals.previewNotShown())
    return
  }
  if (before.preview.mode === mode) {
    reject(requested, alreadyApplied(`the preview is already in ${mode} mode`))
    return
  }
  document.dispatchEvent(new CustomEvent('cut:set-preview-composed', { detail: { composed: raw } }))
  const state = await waitForCommittedState(stateRef, before.state_revision, (current) => current.preview?.mode === mode)
  if (state) answer(requested, state)
  else reject(requested, pageRefusals.previewNotCommitted())
}
