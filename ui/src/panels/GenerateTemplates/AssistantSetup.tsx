import { greyAnswer } from '../../lib/availability'
import { ReasonLine } from '../../lib/availability'

/** The step after "not run": no assistant is set up. The sentence and the step are the shared
 *  rule's (`assistant.needs-setup`), the place only draws them where the answer came back. */
export default function AssistantSetup({ id }: { id: string }) {
  const answer = greyAnswer({ 'assistant.needs-setup': true })
  if (answer.state === 'ready') return null
  return <ReasonLine answer={answer} id={`cut-availability-${id}`} group={id} onNext="surface" />
}
