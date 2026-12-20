import type { VerbResult } from '../lib/client'
import { messageWithNextStep } from '../lib/jobFailureText'
import { publishUserActionMessage } from '../lib/userActionFeedback'

/** A rename has succeeded even when the recent-project index could not follow it. */
export function publishRenameIndexWarning(warnings: VerbResult['warnings']): void {
  const warning = warnings?.find(({ code }) => code === 'projects_index_unavailable' || code === 'projects_index_stale')
  if (!warning) return
  const suggested = warning.suggested_action
  publishUserActionMessage(messageWithNextStep({
    message: warning.message,
    suggested_action: typeof suggested === 'string' ? suggested : undefined,
  }, 'The recent project list may still show the old name.'), {
    source: 'project.rename', code: warning.code, tone: 'info',
  })
}
