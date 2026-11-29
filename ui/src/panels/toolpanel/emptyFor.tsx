// panels/toolpanel/emptyFor — the Empty state a tool panel draws in place of its controls when the thing it works on is
// missing: the rule's ONE sentence (the shared EmptyState with `answer`, `group` and `id`) and, where the rule names a step
// and the place knows how to take it, that step as the starting button. The button carries the same `data-cut-availability-next`
// id as the reason line's step.
import { Button } from '../../ds/controls'
import { EmptyState, type EmptyVariant } from '../../ds/feedback'
import type { GreyAnswer } from '../../lib/availability/types'

export function emptyFor(onNext?: () => void, variant?: EmptyVariant | ((answer: GreyAnswer) => EmptyVariant)) {
  return function renderEmpty(answer: GreyAnswer, line: { id: string; group: string }) {
    const kind = typeof variant === 'function' ? variant(answer) : (variant ?? 'no-selection')
    return (
      <EmptyState
        form="rail"
        variant={kind}
        answer={answer}
        group={line.group}
        id={line.id}
        action={onNext && answer.next?.label
          ? <Button data-cut-availability-next={answer.rule} onClick={onNext}>{answer.next.label}</Button>
          : undefined}
      />
    )
  }
}
