// A requested linked edit must say when it found no picture/sound partner.
import { callVerb, type ControlledVerbArgs, type VerbResult } from '../../lib/client'
import { humanFailureMessage, userVerbFailureMessage, publishUserActionHint, publishUserActionMessage } from '../../lib/userActionFeedback'

type TrimVerb = 'edit.slip' | 'edit.roll' | 'edit.slide_edit'

export function linkedTrimNotice(result: unknown): string | null {
  if (!result || typeof result !== 'object') return null
  const notice = (result as { notice?: unknown }).notice
  return typeof notice === 'string' && notice.trim() ? notice : null
}

/** The API keeps its machine next step; a person sees editor words. */
export function linkedTrimFailure(error: Parameters<typeof humanFailureMessage>[0]): string | null {
  const message = error?.message ?? ''
  if (/linked.*locked|locked.*linked/i.test(message)) return 'The linked picture or sound is on a locked track. Unlock the linked track, then try again.'
  if (/linked-media candidates/i.test(message)) return 'More than one clip matches the linked picture or sound. Remove the duplicate linked clip, then try again.'
  if (/linked.*neighboring clips/i.test(message)) return 'The picture and sound have different neighboring cuts. Align the linked clips and their neighbors, then try again.'
  return null
}

export async function runLinkedTrim<N extends TrimVerb>(name: N, args: ControlledVerbArgs<N>, fallback: string): Promise<VerbResult<unknown> | null> {
  try {
    const result = await callVerb(name, args)
    if (!result.ok) {
      const message = linkedTrimFailure(result.error) ?? userVerbFailureMessage(result, fallback) ?? fallback
      publishUserActionMessage(message, { source: name, code: result.error?.code })
    } else {
      const notice = linkedTrimNotice(result.result)
      if (notice) publishUserActionHint(notice, { source: name })
    }
    return result
  } catch {
    publishUserActionMessage(`${fallback.replace(/[.:;\s]+$/, '')}: the editor could not be reached. Check the connection and try again.`, { source: name, code: 'engine_unreachable' })
    return null
  }
}
