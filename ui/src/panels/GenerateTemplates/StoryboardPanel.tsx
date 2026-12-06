import { displayMediaPath } from '../../lib/mediaPath'
import { engineMediaUrl } from '../../lib/mediaUrl'
import { MediaImage } from '../../lib/MediaImage'
import type { GenerateStoryboardResult } from '../../lib/client'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Icon } from '../../icons'
import { Badge, Button } from '../../ds/controls'
import { NumberField, Select, TextArea, TextField } from '../../ds/inputs'
import { EmptyState, Notice } from '../../ds/feedback'
import { renderNoProject } from './NoProjectState'
import AssistantSetup from './AssistantSetup'
import ResultDetails, { ResultList } from './ResultDetails'
import {
  assistantLabel,
  formatDuration,
  optionValue,
  PROMPT_AGENTS,
  STORYBOARD_MODES,
  safeStoryboardReason,
  statusLabel,
  storyboardModeLabel,
  type Failure,
  type PromptAgent,
  type PromptPolicy,
  type StoryboardMode,
} from './model'

interface StoryboardPanelProps {
  projectReady: boolean
  storyboardInput: string
  storyboardMode: StoryboardMode
  storyboardAgent: PromptAgent
  storyboardAnswers: Record<string, string>
  atMs: number
  storyboardBusy: PromptPolicy | null
  storyboardResult: GenerateStoryboardResult | null
  storyboardError: Failure | null
  onStoryboardInput: (value: string) => void
  onStoryboardMode: (mode: StoryboardMode) => void
  onStoryboardAgent: (agent: PromptAgent) => void
  onAnswer: (questionId: string, value: string) => void
  onAtMs: (value: number) => void
  onRun: (policy: PromptPolicy) => void
}

/** Plan, Preview, Insert. Inside the project group and the brief group: they exist only with a project,
 *  and with no brief they grey together under one line. The step that runs shows its own busy button;
 *  the other two grey with the shared sentence. */
function StoryboardActions({ busy, onRun }: { busy: PromptPolicy | null; onRun: (policy: PromptPolicy) => void }) {
  const plan = useControl('generate-storyboard-plan', { 'operation.running': busy !== null && busy !== 'plan' })
  const preview = useControl('generate-storyboard-preview', { 'operation.running': busy !== null && busy !== 'preview' })
  const insert = useControl('generate-storyboard-insert', { 'operation.running': busy !== null && busy !== 'insert' })
  return (
    <div className="gt-actions gt-actions--three">
      <Button
        data-cut-action="generate-storyboard-plan"
        data-cut-generate-storyboard-plan
        busy={busy === 'plan'}
        availability={plan}
        icon={<Icon name="agent" size={14} />}
        onClick={() => onRun('plan')}
      >
        {busy === 'plan' ? 'Planning...' : 'Plan'}
      </Button>
      <Button
        data-cut-action="generate-storyboard-preview"
        data-cut-generate-storyboard-preview
        busy={busy === 'preview'}
        availability={preview}
        icon={<Icon name="eye" size={14} />}
        onClick={() => onRun('preview')}
      >
        {busy === 'preview' ? 'Previewing...' : 'Preview'}
      </Button>
      <Button
        variant="primary"
        data-cut-action="generate-storyboard-insert"
        data-cut-generate-storyboard-insert
        busy={busy === 'insert'}
        availability={insert}
        icon={<Icon name="effect" size={14} />}
        onClick={() => onRun('insert')}
      >
        {busy === 'insert' ? 'Inserting...' : 'Insert'}
      </Button>
    </div>
  )
}

export default function StoryboardPanel({
  projectReady,
  storyboardInput,
  storyboardMode,
  storyboardAgent,
  storyboardAnswers,
  atMs,
  storyboardBusy,
  storyboardResult,
  storyboardError,
  onStoryboardInput,
  onStoryboardMode,
  onStoryboardAgent,
  onAnswer,
  onAtMs,
  onRun,
}: StoryboardPanelProps) {
  const questions = storyboardResult?.questions ?? []

  return (
    <div className="gt-storyboard" data-cut-generate-storyboard>
      <AvailabilityGroup
        id="generate-storyboard-project"
        conditions={{ 'project.none': !projectReady }}
        blocked="replace"
        renderEmpty={renderNoProject('rail')}
      >
        <section className="gt-storyboard__compose" aria-label="Generate storyboard">
          <TextArea prose
            label="Brief"
            className="gt-storyboard__input"
            data-cut-generate-storyboard-input
            value={storyboardInput}
            onChange={(e) => onStoryboardInput(e.target.value)}
            placeholder="Plan a 12 second launch video with title, lower third, and CTA"
          />

          <div className="gt-dock" data-cut-generate-storyboard-dock>
            <AvailabilityGroup
              id="generate-storyboard-actions"
              conditions={{ 'generate.brief-write': storyboardInput.trim().length === 0 }}
              blocked="grey"
            >
              <StoryboardActions busy={storyboardBusy} onRun={onRun} />
            </AvailabilityGroup>
          </div>

          <div className="gt-prompt__controls">
            <Select
              label="Mode"
              data-cut-generate-storyboard-mode
              value={storyboardMode}
              options={STORYBOARD_MODES.map((m) => ({ value: m, label: storyboardModeLabel(m) }))}
              onChange={(value) => onStoryboardMode(optionValue(STORYBOARD_MODES, value, storyboardMode))}
            />
            <Select
              label="Assistant"
              data-cut-generate-storyboard-agent
              value={storyboardAgent}
              options={PROMPT_AGENTS.map((a) => ({ value: a, label: assistantLabel(a) }))}
              onChange={(value) => onStoryboardAgent(optionValue(PROMPT_AGENTS, value, storyboardAgent))}
            />
            <div className="gt-field">
              <span className="gt-field__label">Timeline start</span>
              <NumberField
                data-cut-generate-storyboard-at-ms
                aria-label="Timeline start in milliseconds"
                value={atMs}
                min={0}
                unit="ms"
                integer
                errorText="Enter a whole number of milliseconds."
                onPreview={onAtMs}
                onCommit={onAtMs}
              />
            </div>
          </div>

          {questions.length > 0 && (
            <div className="gt-questions" data-cut-generate-storyboard-questions={questions.length}>
              {questions.map((question, index) => (
                <div
                  className="gt-field gt-question"
                  data-cut-generate-storyboard-question
                  data-cut-generate-storyboard-question-id={question.id}
                  key={question.id}
                >
                  <span className="gt-field__label">Question {index + 1}</span>
                  <span className="gt-question__prompt">{question.prompt}</span>
                  {question.choices?.length ? (
                    <Select
                      aria-label={`Answer to question ${index + 1}`}
                      data-cut-generate-storyboard-answer={question.id}
                      value={storyboardAnswers[question.id] || null}
                      placeholder="Choose answer"
                      options={question.choices.map((choice) => ({ value: choice, label: choice }))}
                      onChange={(value) => onAnswer(question.id, value)}
                    />
                  ) : (
                    <TextField prose
                      aria-label={`Answer to question ${index + 1}`}
                      data-cut-generate-storyboard-answer={question.id}
                      value={storyboardAnswers[question.id] ?? ''}
                      onChange={(e) => onAnswer(question.id, e.target.value)}
                    />
                  )}
                </div>
              ))}
            </div>
          )}


          {storyboardError && (
            <Notice
              tone="error"
              live="assertive"
              title={storyboardError.detail ? storyboardError.message : undefined}
              data-cut-generate-storyboard-error
              data-cut-error-code={storyboardError.code}
            >
              {storyboardError.detail ?? storyboardError.message}
            </Notice>
          )}
        </section>

        <aside className="gt-storyboard__evidence" aria-label="Generate storyboard evidence">
          <div className="gt-prompt__status" data-cut-generate-storyboard-status>
            <Badge status={storyboardResult?.status === 'completed' ? 'success' : storyboardResult?.status === 'error' ? 'error' : 'neutral'}>
              {statusLabel(storyboardResult?.status)}
            </Badge>
            <span>{storyboardResult ? (storyboardResult.evidence.mutated ? 'Changed the timeline' : 'Timeline unchanged') : storyboardModeLabel(storyboardMode)}</span>
          </div>

          {(storyboardResult?.reason || (storyboardResult && storyboardResult.status !== 'completed' && storyboardResult.next_actions.length > 0)) && (
            <Notice
              tone={storyboardResult.status === 'completed' ? 'neutral' : storyboardResult.status === 'not_run' ? 'warning' : 'error'}
              live="polite"
              title={safeStoryboardReason(storyboardResult.status, storyboardResult.reason)}
            >
              {storyboardResult.status !== 'completed' && storyboardResult.next_actions.length > 0 && (
                <span className="gt-storyboard__next-actions" role="list" data-cut-generate-storyboard-next-actions>
                  {storyboardResult.next_actions.map((action, index) => (
                    <span key={`${index}-${action}`} role="listitem">{action}</span>
                  ))}
                </span>
              )}
            </Notice>
          )}
          {storyboardResult?.status === 'not_run' && <AssistantSetup id="generate-storyboard-assistant" />}

          {storyboardResult && (
            <ResultList
              data-cut-generate-storyboard-evidence
              items={[
                { label: 'Scenes', value: storyboardResult.evidence.scene_count },
                { label: 'Duration', value: formatDuration(storyboardResult.evidence.duration_ms) },
                { label: 'Templates', value: storyboardResult.evidence.template_ids.join(', ') || 'none' },
                { label: 'Brief', value: storyboardResult.evidence.brief_fields.stated.join(', ') || 'none' },
              ]}
            />
          )}

          <div className="gt-storyboard__scenes" data-cut-generate-storyboard-scenes>
            {storyboardResult?.storyboard?.scenes?.length ? (
              storyboardResult.storyboard.scenes.map((scene) => (
                <div
                  key={scene.scene_id}
                  className="gt-storyboard__scene"
                  data-cut-generate-storyboard-scene
                  data-cut-generate-storyboard-scene-id={scene.scene_id}
                >
                  <span className="gt-storyboard__scene-top">
                    <strong>{scene.index}. {scene.role}</strong>
                    <em>{formatDuration(scene.range_ms[1] - scene.range_ms[0])}</em>
                  </span>
                  <span>{scene.template_id ?? scene.source}</span>
                  {scene.screen_text && <small>{scene.screen_text}</small>}
                </div>
              ))
            ) : (
              <EmptyState form="rail" variant="no-content" icon={false} text="Your scenes will appear here." />
            )}
          </div>

          {storyboardResult?.preview?.scenes?.length ? (
            <div className="gt-storyboard__previews" data-cut-generate-storyboard-preview-result>
              {storyboardResult.preview.scenes.map((scene) => (
                <figure key={scene.scene_id} className="gt-storyboard__preview">
                  {scene.url ? (
                    <MediaImage
                      data-cut-generate-storyboard-preview-img
                      src={engineMediaUrl(scene.url)}
                      alt={`${scene.scene_id} preview`}
                    />
                  ) : (
                    <div className="gt-note">Preview unavailable. The preview file is {displayMediaPath(scene.path)}; try again.</div>
                  )}
                  <figcaption>
                    <span>{scene.scene_id}</span>
                    <code>{scene.preview_id}</code>
                  </figcaption>
                </figure>
              ))}
            </div>
          ) : null}

          {storyboardResult?.insert && (
            <ResultDetails
              listProps={{ 'data-cut-generate-storyboard-insert-result': true }}
              items={[
                { label: 'Undo points', value: storyboardResult.insert.checkpoints.join(', ') },
                { label: 'Steps', value: storyboardResult.insert.op_ids.join(', ') },
                { label: 'Clips', value: storyboardResult.insert.clips.join(', ') || 'none' },
                { label: 'Assets', value: storyboardResult.insert.assets.join(', ') || 'none' },
                { label: 'Scenes', value: storyboardResult.insert.scenes.length },
                { label: 'How to undo', value: storyboardResult.insert.restore_hint },
              ]}
            />
          )}
        </aside>
      </AvailabilityGroup>
    </div>
  )
}
