import { engineMediaUrl } from '../../lib/mediaUrl'
import { MediaImage } from '../../lib/MediaImage'
import type { GenerateFromPromptResult } from '../../lib/client'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Icon } from '../../icons'
import { Badge, Button } from '../../ds/controls'
import { NumberField, Select, TextArea } from '../../ds/inputs'
import { EmptyState, Notice } from '../../ds/feedback'
import { renderNoProject } from './NoProjectState'
import AssistantSetup from './AssistantSetup'
import ResultDetails, { ResultList } from './ResultDetails'
import {
  assistantLabel,
  optionValue,
  PROMPT_AGENTS,
  PROMPT_POLICIES,
  statusLabel,
  type Failure,
  type PromptAgent,
  type PromptPolicy,
} from './model'
import { Hint } from '../../components/Hint'

interface PromptPanelProps {
  projectReady: boolean
  selectedId: string | null
  promptText: string
  promptPolicy: PromptPolicy
  promptAgent: PromptAgent
  atMs: number
  promptBusy: boolean
  promptResult: GenerateFromPromptResult | null
  error: Failure | null
  onPromptText: (value: string) => void
  onPromptPolicy: (policy: PromptPolicy) => void
  onPromptAgent: (agent: PromptAgent) => void
  onAtMs: (value: number) => void
  onRun: () => void
}

const PROMPT_POLICY_LABEL: Record<PromptPolicy, string> = {
  plan: 'Plan only',
  preview: 'Create preview',
  insert: 'Add to timeline',
}

function templateName(id: string): string {
  const words = id.split('.').slice(1).join(' ').replaceAll('-', ' ').trim()
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : 'Generated design'
}

/** The one action of this tab. It lives inside the project group, so it exists only with a project. */
function PromptRun({ empty, busy, onRun }: { empty: boolean; busy: boolean; onRun: () => void }) {
  const run = useControl('generate-prompt-run', { 'generate.prompt-describe': empty })
  return (
    <Button
      variant="primary"
      className="gt-prompt__run"
      data-cut-action="generate-prompt-run"
      data-cut-generate-prompt-run
      busy={busy}
      availability={run}
      reasonPlace="inline"
      icon={<Icon name="agent" size={14} />}
      onClick={() => onRun()}
    >
      {busy ? 'Generating...' : 'Generate from prompt'}
    </Button>
  )
}

export default function PromptPanel({
  projectReady,
  selectedId,
  promptText,
  promptPolicy,
  promptAgent,
  atMs,
  promptBusy,
  promptResult,
  error,
  onPromptText,
  onPromptPolicy,
  onPromptAgent,
  onAtMs,
  onRun,
}: PromptPanelProps) {
  return (
    <div className="gt-prompt" data-cut-generate-prompt-panel>
      <AvailabilityGroup
        id="generate-prompt-project"
        conditions={{ 'project.none': !projectReady }}
        blocked="replace"
        renderEmpty={renderNoProject('rail')}
      >
        <section className="gt-prompt__compose" aria-label="Generate from prompt">
          <TextArea prose
            label="Describe the result"
            className="gt-prompt__input"
            data-cut-generate-prompt-input
            value={promptText}
            onChange={(e) => onPromptText(e.target.value)}
            placeholder="Create a clean lower third for Marta"
          />

          <div className="gt-dock" data-cut-generate-prompt-dock>
            <PromptRun empty={promptText.trim().length === 0} busy={promptBusy} onRun={onRun} />
          </div>

          <div className="gt-prompt__controls">
            <Select
              label="Result"
              data-cut-generate-prompt-policy
              value={promptPolicy}
              options={PROMPT_POLICIES.map((p) => ({ value: p, label: PROMPT_POLICY_LABEL[p] }))}
              onChange={(value) => onPromptPolicy(optionValue(PROMPT_POLICIES, value, promptPolicy))}
            />
            <Select
              label="Assistant"
              data-cut-generate-prompt-agent
              value={promptAgent}
              options={PROMPT_AGENTS.map((a) => ({ value: a, label: assistantLabel(a) }))}
              onChange={(value) => onPromptAgent(optionValue(PROMPT_AGENTS, value, promptAgent))}
            />
            <div className="gt-field">
              <span className="gt-field__label">Timeline start</span>
              <NumberField
                data-cut-generate-prompt-at-ms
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

          <div className="gt-prompt__hint">
            <span>Template</span>
            <Hint as="code" tip={selectedId ?? undefined}>{selectedId ? templateName(selectedId) : 'Chosen automatically'}</Hint>
          </div>


          {error && (
            <Notice tone="error" live="assertive" data-cut-generate-prompt-error data-cut-error-code={error.code}>
              {error.message}
            </Notice>
          )}
        </section>

        <aside className="gt-prompt__evidence" aria-label="Generate prompt evidence">
          <div className="gt-prompt__status" data-cut-generate-prompt-status>
            <Badge status={promptResult?.status === 'completed' ? 'success' : promptResult?.status === 'error' ? 'error' : 'neutral'}>
              {statusLabel(promptResult?.status)}
            </Badge>
            <span>{promptResult?.backend ? String(promptResult.backend.provider ?? 'assistant') : promptAgent === 'auto' ? 'Chosen automatically' : promptAgent}</span>
          </div>

          {promptResult?.reason && (
            <Notice
              tone={promptResult.status === 'completed' ? 'neutral' : promptResult.status === 'not_run' ? 'warning' : 'error'}
              live="polite"
            >
              {promptResult.reason}
            </Notice>
          )}
          {promptResult?.status === 'not_run' && <AssistantSetup id="generate-prompt-assistant" />}

          {promptResult?.plan && (
            <ResultList
              data-cut-generate-prompt-plan
              items={[
                { label: 'Design', value: templateName(promptResult.plan.template_id) },
                { label: 'Confidence', value: promptResult.plan.confidence == null ? 'Not scored' : `${Math.round(promptResult.plan.confidence * 100)}%` },
              ]}
            />
          )}

          <div className="gt-preview" data-cut-generate-prompt-preview-pane>
            {promptResult?.preview?.url ? (
              <MediaImage
                data-cut-generate-prompt-preview-img
                src={engineMediaUrl(promptResult.preview.url)}
                alt={`${promptResult.plan?.template_id ?? 'Generate'} prompt preview`}
              />
            ) : promptResult?.preview ? (
              <div className="gt-note">Preview unavailable. Check the preview details and try again.</div>
            ) : (
              <EmptyState form="rail" variant="no-content" icon={false} text="Your preview will appear here." />
            )}
          </div>

          {promptResult?.preview && (
            <ResultDetails
              listProps={{ 'data-cut-generate-prompt-preview-result': true }}
              items={[
                { label: 'Preview', value: promptResult.preview.preview_id },
                { label: 'Size', value: `${promptResult.preview.width}x${promptResult.preview.height}` },
                { label: 'Built with', value: promptResult.preview.lowering.verb },
              ]}
            />
          )}

          {promptResult?.insert && (
            <ResultDetails
              listProps={{ 'data-cut-generate-prompt-insert-evidence': true }}
              items={[
                { label: 'Undo point', value: String(promptResult.insert.checkpoint.id ?? '') },
                { label: 'Steps', value: promptResult.insert.op_ids.join(', ') },
                { label: 'Clips', value: promptResult.insert.clips.join(', ') || 'none' },
                { label: 'Assets', value: promptResult.insert.assets.join(', ') || 'none' },
                { label: 'Built with', value: promptResult.insert.lowering.verb },
                { label: 'How to undo', value: promptResult.insert.restore_hint },
              ]}
            />
          )}
        </aside>
      </AvailabilityGroup>
    </div>
  )
}
