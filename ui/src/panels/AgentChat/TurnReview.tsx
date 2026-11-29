// The review block under an applied agent turn: what was asked, what changed, and four ways
// forward (Preview, Compare edits, Step back, Ask replacement). Each button that cannot run
// now says why with its own sentence (GREYING.md); a request that is stepping back shows
// its own busy state. One literal id per kind of button: every turn calls the same
// useControl ids (the registry holds several instances of one id).

import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Icon } from '../../icons'
import type { AgentChatTurn } from './session'

export interface TurnReviewProps {
  turn: AgentChatTurn
  /** The turn belongs to the open project (identity compared by the owner of the log). */
  sameProject: boolean
  onPreview: () => void
  onDiff: () => void
  onStepBack: () => void
  onReplace: () => void
}

export default function TurnReview({ turn: t, sameProject, onPreview, onDiff, onStepBack, onReplace }: TurnReviewProps) {
  const review = t.review
  const diff = useControl('chat-diff', { 'transcript.turn-no-changes': !review?.tip || !review.baseline })
  const stepBack = useControl('chat-step-back', {
    'transcript.turn-stepped-back': t.reviewState === 'reverted',
    'transcript.turn-other-project': !sameProject,
    'transcript.turn-no-changes': !review?.tip,
    'transcript.turn-compare-first': !!review && !review.revert_safe,
  })
  const replace = useControl('chat-replace', {
    'transcript.turn-busy': !!t.reviewBusy,
    'transcript.turn-no-request': !t.request,
    'transcript.turn-other-project': !sameProject,
  })
  if (!review) return null
  const others = review.concurrent_actions.length
  return (
    <div
      className="chat__review"
      data-cut-chat-review={t.reviewState ?? 'applied'}
      data-cut-chat-revert-safe={review.revert_safe ? 'true' : 'false'}
    >
      <div className="chat__review-head">
        <span className="chat__review-title">Applied change</span>
        <span className={`chat__review-state chat__review-state--${t.reviewState ?? 'applied'}`}>
          {t.reviewState === 'reverted' ? 'Stepped back' : t.reviewState === 'replacement' ? 'Ready to replace' : 'Applied'}
        </span>
      </div>
      <div className="chat__review-plan" data-cut-chat-plan>
        <span>Request</span>
        <p>{t.plan?.request ?? t.request}</p>
      </div>
      {!review.revert_safe && others > 0 && (
        <div className="chat__review-warning" data-cut-chat-review-concurrent>
          {others} other change{others === 1 ? ' was' : 's were'} made after this one.
        </div>
      )}
      {review.diff_error && <div className="chat__review-warning">{review.diff_error}</div>}
      {t.reviewError && <div className="chat__review-error" data-cut-chat-review-error>{t.reviewError}</div>}
      <div className="chat__review-actions">
        <Button size="sm" data-cut-chat-preview tooltip="Show the current composed frame" icon={<Icon name="eye" size={14} />} onClick={onPreview}>
          Preview
        </Button>
        <Button size="sm" data-cut-action="chat-diff" data-cut-chat-diff tooltip="Inspect this turn in Compare edits" icon={<Icon name="diff" size={14} />} availability={diff} onClick={onDiff}>
          Compare edits
        </Button>
        <Button
          size="sm"
          data-cut-action="chat-step-back"
          data-cut-chat-step-back
          tooltip="Undo this complete Agent Chat turn to its history baseline"
          icon={<Icon name="undo" size={14} />}
          busy={t.reviewBusy}
          availability={stepBack}
          onClick={onStepBack}
        >
          Step back
        </Button>
        <Button
          size="sm"
          data-cut-action="chat-replace"
          data-cut-chat-replace
          tooltip="Reuse this request with the same target re-resolved against the current project"
          icon={<Icon name="redo" size={14} />}
          availability={replace}
          onClick={onReplace}
        >
          Ask replacement
        </Button>
      </div>
    </div>
  )
}
