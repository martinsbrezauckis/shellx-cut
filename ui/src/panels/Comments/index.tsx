// panels/Comments/index.tsx — timecoded review notes and Agent Chat handoff.
// A comment is a durable editing target. “Make changes” uses the normal Agent
// Chat conversation; it never opens a parallel Draft/Apply provider workflow.

import { useCallback, useEffect, useMemo, useState } from 'react'
import { useMediaUrl } from '../../lib/MediaImage'
import { openFreshMediaLink } from '../../lib/MediaDownloadLink'
import { callVerb, exportUrl, type Comment, type Project } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { commentTargetConflicts, createCommentChatTimelineTarget, type ChatTimelineTarget } from '../../lib/chatTimelineTarget'
import { resolveCommentTime, type ResolvedCommentTime } from '../../lib/commentAnchors'
import { pickReviewFeedback } from '../../lib/tauri'
import { Availability, AvailabilityGroup, availabilitySentence, explainIfUnavailable, useAvailability, useControl } from '../../lib/availability'
import { Button, IconButton, Tabs } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { Panel } from '../../ds/containers'
import { Dialog } from '../../ds/overlays'
import { EmptyState } from '../../ds/feedback'
import { humanFailureMessage, publishUserActionDone, publishUserActionHint, publishUserActionMessage } from '../../lib/userActionFeedback'
import { stepFor } from '../drawers/StartState'
import { timecode } from '../Timeline/layout'
import { Icon } from '../../icons'
import { TemporalRange } from '../../components/TemporalNavigation'
import './comments.css'
import { Hint } from '../../components/Hint'

const requestFailed = () => ({ ok: false as const, error: { message: 'Could not complete the request.' } })

const FILTERS = ['all', 'open', 'addressed', 'dismissed'] as const
type Filter = (typeof FILTERS)[number]
const FILTER_LABEL: Record<Filter, string> = { all: 'All', open: 'Open', addressed: 'Done', dismissed: 'Dismissed' }

interface Props {
  project: Project | null
  playheadMs: number
  selectedClipIds: string[]
  selectedRange: [number, number] | null
  onSeek: (ms: number) => void
  onCollapse: () => void
  focus?: { id: string; n: number } | null
}

export default function Comments({
  project,
  playheadMs,
  selectedClipIds,
  selectedRange,
  onSeek,
  onCollapse,
  focus,
}: Props) {
  const importAvailability = useAvailability('shell.desktop')
  const comments = useMemo(() => project?.comments ?? [], [project])
  const [filter, setFilter] = useState<Filter>('all')
  const [text, setText] = useState('')
  const [selected, setSelected] = useState<string | null>(null)
  const [pending, setPending] = useState<{ target: ChatTimelineTarget; text: string; conflicts: string[] } | null>(null)
  const [handoffBusy, setHandoffBusy] = useState<'export' | 'import' | null>(null)
  const [reviewPackage, setReviewPackage] = useState<string | null>(null)
  const reviewPackageUrl = useMediaUrl(reviewPackage)
  // Done and failure notes are toasts (the app's one message place); the person is not asked to dismiss a note in the rail.
  const flash = (message: string) => publishUserActionMessage(message, { source: 'comments' })
  const done = (message: string) => publishUserActionDone(message, { source: 'comments' })
  const hint = (message: string) => publishUserActionHint(message, { source: 'comments' })

  const counts = useMemo(() => ({
    all: comments.length,
    open: comments.filter((comment) => comment.status === 'open').length,
    addressed: comments.filter((comment) => comment.status === 'addressed').length,
    dismissed: comments.filter((comment) => comment.status === 'dismissed').length,
  }), [comments])
  const shown = useMemo(() => comments
    .filter((comment) => filter === 'all' || comment.status === filter)
    .map((comment) => ({
      comment,
      time: resolveCommentTime(project, comment),
      target: createCommentChatTimelineTarget({ project, comment }),
    }))
    .sort((a, b) => a.time.atMs - b.time.atMs), [comments, filter, project])

  const add = useCallback(async () => {
    const value = text.trim()
    if (!value || !project) return
    const response = await callVerb('comment.add', {
      at_ms: Math.max(0, Math.round(playheadMs)),
      text: value,
      author: 'me',
    }).catch(requestFailed)
    if (response.ok) setText('')
    else flash(messageWithNextStep(response.error, 'The note could not be added.'))
  }, [playheadMs, project, text])

  const resolve = useCallback(async (id: string, status: Comment['status']) => {
    const response = await callVerb('comment.resolve', { comment_id: id, status }).catch(requestFailed)
    if (!response.ok) flash(messageWithNextStep(response.error, 'The change could not be saved.'))
  }, [])

  const exportReview = useCallback(async () => {
    if (!project || handoffBusy) return
    setHandoffBusy('export')
    const response = await callVerb('comment.export', {})
    setHandoffBusy(null)
    if (!response.ok) return flash(humanFailureMessage(response.error, 'The review package could not be made. Try again.'))
    const path = (response.result as { path?: string } | undefined)?.path
    if (!path) return flash('The review package could not be made. Try again.')
    setReviewPackage(exportUrl(path))
    done('Review package ready.')
  }, [handoffBusy, project])

  const importReview = useCallback(async () => {
    if (!project || handoffBusy) return
    if (importAvailability.state === 'absent') return hint(availabilitySentence('shell.desktop'))
    const path = await pickReviewFeedback()
    if (!path) return
    setHandoffBusy('import')
    const response = await callVerb('comment.import', { path, expected_project_origin_sha256: project.project_identity?.origin_path_sha256 })
    setHandoffBusy(null)
    if (!response.ok) return flash(humanFailureMessage(response.error, 'The feedback could not be imported. Try again.'))
    const count = (response.result as { count?: number } | undefined)?.count ?? 0
    done(`Imported ${count} review ${count === 1 ? 'note' : 'notes'}.`)
  }, [handoffBusy, project, importAvailability.state])

  const sendComment = (target: ChatTimelineTarget, text: string) => {
    setPending(null)
    if (project?.project_revision !== target.project_revision ||
        project.project_identity?.origin_path_sha256 !== target.project_identity.origin_path_sha256 ||
        !comments.some(comment => comment.id === target.comment_id && comment.text === text)) {
      return hint('The project changed. Open the comment again to check its timing.')
    }
    document.dispatchEvent(new CustomEvent('cut:open-chat', {
      detail: { prompt: `Make this change: ${text}`, target, submit: true },
    }))
  }

  const askAgent = (comment: Comment, target: ChatTimelineTarget | null) => {
    if (!target) return hint('Open the project first.')
    const conflicts = commentTargetConflicts(target, { project, selectedClipIds, selectedRange })
    if (conflicts.length) setPending({ target, text: comment.text, conflicts })
    else sendComment(target, comment.text)
  }

  useEffect(() => {
    if (!focus?.id) return
    setFilter('all')
    setSelected(focus.id)
    window.setTimeout(() => document.querySelector(`[data-cut-comment="${focus.id}"]`)?.scrollIntoView({ block: 'nearest' }), 0)
  }, [focus])

  useEffect(() => { setReviewPackage(null) }, [project?.name])

  const exportAnswer = useControl('comment-export-review', { 'drawers.review-transfer': handoffBusy === 'import' })
  const importAnswer = useControl('comment-import-feedback', { 'drawers.review-transfer': handoffBusy === 'export' })
  const addAnswer = useControl('comment-add', { 'drawers.comment-empty': !text.trim() })
  const total = comments.length

  const header = (
    <>
      <Availability rule="shell.desktop">
        <IconButton
          size="xs" label="Import review feedback" tooltip="Import review feedback" icon={<Icon name="import" size={14} />}
          busy={handoffBusy === 'import'} availability={importAnswer}
          data-cut-action="comment-import-feedback" onClick={() => void importReview()}
        />
      </Availability>
      <IconButton
        size="xs" label="Export review package" tooltip="Export review package" icon={<Icon name="share" size={14} />}
        busy={handoffBusy === 'export'} availability={exportAnswer}
        data-cut-action="comment-export-review" onClick={() => void exportReview()}
      />
      <IconButton size="xs" label="Hide comments" tooltip="Hide comments" shortcut="Ctrl+Shift+C" icon={<Icon name="chevronLeft" size={14} />} data-cut-action="comments-collapse" onClick={onCollapse} />
    </>
  )
  const collapseOnly = (
    <IconButton size="xs" label="Hide comments" tooltip="Hide comments" shortcut="Ctrl+Shift+C" icon={<Icon name="chevronLeft" size={14} />} data-cut-action="comments-collapse" onClick={onCollapse} />
  )
  const title = <>Comments{total > 0 && <span className="cm__count">{total}</span>}</>

  const emptyPanel = (answer: Parameters<typeof stepFor>[0], line: { id: string; group: string }) => {
    const step = stepFor(answer)
    return (
      <Panel as="section" variant="flush" className="panel cm" data-cut-panel="comments" title={title} actions={collapseOnly}
        replacement={(
          <EmptyState
            form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
            action={step ? <Button variant={answer.rule === 'project.none' || answer.rule === 'project.no-media' ? 'secondary' : 'cut'} data-cut-action="comments-start-step" onClick={step.run}>{step.label}</Button> : undefined}
          />
        )} />
    )
  }

  const toolbar = (
    <>
      {reviewPackageUrl && reviewPackage && <a className="cm__package" data-cut-review-package href={reviewPackageUrl} target="_blank" rel="noreferrer"
        onClick={(event) => openFreshMediaLink(event, reviewPackage, flash)}
        onAuxClick={(event) => { if (event.button === 1) openFreshMediaLink(event, reviewPackage, flash) }}><Icon name="link" size={14} />Open review page</a>}
      <div className="cm__filters">
        <Tabs
          label="Comment status filter"
          variant="pill"
          size="md"
          value={filter}
          onChange={(value) => setFilter(value as Filter)}
          tabs={FILTERS.map((value) => ({ value, label: FILTER_LABEL[value], count: counts[value] > 0 ? counts[value] : undefined, props: { 'data-cut-comment-filter': value } }))}
        />
      </div>
      <div className="cm__add">
        <Hint className="cm__add-tc" tip="The comment lands at the playhead">{timecode(playheadMs)}</Hint>
        <TextField prose
          aria-label="Review note" data-cut-comment-input placeholder="Add a review note…" value={text}
          onChange={(event) => setText(event.target.value)}
          onKeyDown={(event) => { if (event.key === 'Enter' && !explainIfUnavailable('comment-add')) void add() }}
        />
        <IconButton size="sm" variant="primary" label="Add comment" tooltip="Add comment at the playhead" shortcut="Enter" icon={<Icon name="return" size={14} />} availability={addAnswer} data-cut-action="comment-add" onClick={() => void add()} />
      </div>
    </>
  )

  return (
    <AvailabilityGroup id="comments-start" conditions={{ 'project.none': project === null }} blocked="replace" renderEmpty={emptyPanel}>
    <Panel as="section" variant="flush" className="panel cm" data-cut-panel="comments" title={title} actions={header} toolbar={toolbar} padded={false}>
      <div className="cm__list">
        {shown.length === 0 ? (
          <div data-cut-comment-empty>
            {total === 0 ? (
              <EmptyState form="rail" variant="no-content" title="No comments yet" text="Move the playhead to a moment and add a review note." />
            ) : (
              <EmptyState
                form="rail" variant="no-content" title={`No ${FILTER_LABEL[filter].toLowerCase()} comments`} text="Other comments are hidden by this tab."
                action={<Button variant="cut" data-cut-action="comments-show-all" onClick={() => setFilter('all')}>Show all comments</Button>}
              />
            )}
          </div>
        ) : shown.map(({ comment, time, target }) => (
          <CommentRow key={comment.id} comment={comment} time={time} targetLabel={target?.label ?? null} selected={selected === comment.id} onToggle={() => setSelected((current) => current === comment.id ? null : comment.id)} onSeek={() => onSeek(time.atMs)} onAskAgent={() => askAgent(comment, target)} onDone={() => void resolve(comment.id, comment.status === 'addressed' ? 'open' : 'addressed')} onDismiss={() => void resolve(comment.id, comment.status === 'dismissed' ? 'open' : 'dismissed')} />
        ))}
      </div>
      {pending && (
        <Dialog size="sm" role="alertdialog" title="Use the comment’s timing?" data-cut-comment-target-conflict
          description="The timeline selection differs. Agent Chat will use the comment’s timing and can edit the project."
          onClose={() => setPending(null)}
          closeProps={{ 'data-cut-comment-target-close': '' }}
          footer={<>
            <Button data-autofocus data-cut-comment-target-cancel onClick={() => setPending(null)}>Cancel</Button>
            <Button variant="primary" data-cut-comment-target-confirm onClick={() => sendComment(pending.target, pending.text)}>Use comment</Button>
          </>}>
          <strong>{pending.target.label}</strong>
          {pending.conflicts.map(label => <div key={label}>{label}</div>)}
        </Dialog>
      )}
    </Panel>
    </AvailabilityGroup>
  )
}

interface RowProps {
  comment: Comment
  time: ResolvedCommentTime
  targetLabel: string | null
  selected: boolean
  onToggle: () => void
  onSeek: () => void
  onAskAgent: () => void
  onDone: () => void
  onDismiss: () => void
}

function CommentRow({ comment, time, targetLabel, selected, onToggle, onSeek, onAskAgent, onDone, onDismiss }: RowProps) {
  const bodyId = `comment-body-${comment.id}`
  const fallbackTargetLabel = time.endMs != null && time.endMs > time.atMs
    ? `Comment target: ${timecode(time.atMs)}–${timecode(time.endMs)}`
    : `Comment target: ${timecode(time.atMs)}`
  return (
    <div className={`cm__row cm__row--${comment.status} ${selected ? 'cm__row--sel' : ''}`} data-cut-comment={comment.id} data-cut-comment-status={comment.status} data-cut-comment-anchor={time.status}>
      <div className="cm__row-head" onClick={onToggle}>
        <IconButton size="xs" className="cm__row-caret" label={selected ? 'Hide comment actions' : 'Show comment actions'} icon={<Icon name={selected ? 'chevronDown' : 'chevronRight'} size={14} />} data-cut-comment-disclosure aria-expanded={selected} aria-controls={bodyId} onClick={(event) => { event.stopPropagation(); onToggle() }} />
        <TemporalRange rangeMs={[time.atMs, time.endMs ?? time.atMs]} format={timecode} className="cm__tc" data={{ 'data-cut-action': 'comment-seek' }} tooltip="Jump to this moment" onClick={(event) => event.stopPropagation()} onActivate={onSeek}>{timecode(time.atMs)}{time.endMs != null ? `–${timecode(time.endMs)}` : ''}</TemporalRange>
        <Hint className={`cm__dot cm__dot--${comment.status}`} tip={comment.status} aria-hidden="true" />
        {time.status === 'stale' && <Hint className="cm__anchor cm__anchor--stale" tip="Original clip was removed; showing the saved timeline time">Stale</Hint>}
        <span className="cm__text">{comment.text}</span>
      </div>
      {selected && <div className="cm__body" id={bodyId}>
        <div className="cm__meta">{comment.author} · {comment.status}{comment.review_source && <span className="cm__source" data-cut-comment-source={comment.review_source.render_id}> · External · {comment.review_source.render_id}</span>}</div>
        <div className="cm__target" data-cut-comment-target>{targetLabel ?? fallbackTargetLabel}</div>
        <div className="cm__actions">
          <Button size="sm" variant="quiet" icon={<Icon name="agent" size={14} />} tooltip="Send this comment and its exact timeline target to Agent Chat" data-cut-action="comment-make-changes" onClick={onAskAgent}>Make changes</Button>
          <Button size="sm" variant="quiet" icon={<Icon name={comment.status === 'addressed' ? 'rotateCw' : 'check'} size={14} />} tooltip={comment.status === 'addressed' ? 'Reopen this comment' : 'Mark this comment done'} data-cut-action="comment-done" onClick={onDone}>{comment.status === 'addressed' ? 'Reopen' : 'Done'}</Button>
          <Button size="sm" variant="quiet" icon={<Icon name={comment.status === 'dismissed' ? 'rotateCw' : 'close'} size={14} />} tooltip={comment.status === 'dismissed' ? 'Reopen this comment' : 'Dismiss — won’t act on it'} data-cut-action="comment-dismiss" onClick={onDismiss}>{comment.status === 'dismissed' ? 'Reopen' : 'Dismiss'}</Button>
        </div>
      </div>}
    </div>
  )
}
