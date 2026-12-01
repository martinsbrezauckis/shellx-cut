// The Recipes drawer's pieces: parameter fields, the stage lists, the plan and the run report. The drawer and its
// state machine are in index.tsx; every control here is a shared component.
import { Icon } from '../../icons'
import { Button, IconButton } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { Notice } from '../../ds/feedback'
import { Select, TextField } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import { humanFailureMessage, humanFailureReason } from '../../lib/userActionFeedback'
import type { RecipeDryRun, RecipeGate, RecipeManifest, RecipeParam, RecipeReport } from '../../lib/client'
import type { TimelineClipOption } from './model'

/** A gate as a compact line ("lufs · cut_on_word"); null when there is none. Only shown inside Details. */
export function gateLabel(gate: RecipeGate | null | undefined): string | null {
  if (!gate) return null
  const parts: string[] = []
  if (gate.checks?.length) parts.push(...gate.checks)
  if (gate.state?.length) parts.push(...gate.state.map((s) => `${s.fact} ${s.op}${s.value != null ? ` ${s.value}` : ''}`))
  return parts.length ? parts.join(' · ') : null
}

/** A stage's interpolated arguments for the Details view; the threaded `rationale` is provenance, not an edit parameter. */
export function argsLabel(args: Record<string, unknown> | undefined): string {
  if (!args) return ''
  const entries = Object.entries(args).filter(([k]) => k !== 'rationale')
  if (entries.length === 0) return ''
  return entries.map(([k, v]) => `${k}: ${typeof v === 'object' ? JSON.stringify(v) : String(v)}`).join('  ')
}

export function recipePlanErrorMessage(result: unknown, error: { code?: string; message?: string } | null | undefined): string {
  const r = result as { status?: unknown; reason?: unknown; message?: unknown; error?: { code?: string; message?: string } } | null | undefined
  const detail = (typeof r?.reason === 'string' && r.reason.trim()) ||
    r?.error?.message || (typeof r?.message === 'string' && r.message.trim()) || error?.message
  const reason = humanFailureReason(detail, 'Could not plan this recipe')
  return humanFailureMessage({ ...error, ...r?.error, message: reason }, 'Could not plan this recipe')
}

export function recipeSummaryText(summary: string): string {
  return humanFailureReason(summary, 'The recipe stopped. Review the details below.')
}

export function cleanStageText(value: string | null | undefined): string {
  const text = String(value ?? '').trim()
  if (!text) return ''
  return text.charAt(0).toUpperCase() + text.slice(1)
}

export function recipeOptionLabel(paramName: string, option: string): string {
  if ((paramName === 'intensity' || paramName === 'aggressiveness') && option === 'jumpy') return 'Tight'
  return cleanStageText(option.replaceAll('_', ' '))
}

/** A parameter's name as words: the source clip is "Source clip"; others, the name with spaces. */
export function paramLabel(name: string): string {
  if (name === 'asset') return 'Source clip'
  return cleanStageText(name.replaceAll('_', ' '))
}

export function stageTitle(stage: { id?: string; verb?: string; rationale?: string }): string {
  switch (stage.id) {
    case 'transcribe': return 'Create transcript'
    case 'analyze': return 'Find pauses'
    case 'retakes': return 'Remove repeated takes'
    case 'tighten': return 'Remove long pauses'
    case 'fillers': return 'Remove filler words'
    case 'voice': return 'Clean voice audio'
    case 'captions': return 'Add captions'
    case 'render': return 'Render final video'
    case 'trim_edges': return 'Trim start and end'
    case 'bundle': return 'Make social versions'
    case 'mask': return 'Mask selected area'
    case 'publish': return 'Export for platform'
    default: break
  }
  switch (stage.verb) {
    case 'media.transcribe': return 'Create transcript'
    case 'media.perception': return 'Find pauses'
    case 'transcript.remove_retakes': return 'Remove repeated takes'
    case 'transcript.remove_silences': return 'Remove long pauses'
    case 'transcript.remove_fillers': return 'Remove filler words'
    case 'audio.cleanup_voice': return 'Clean voice audio'
    case 'captions.generate': return 'Add captions'
    case 'render.final': return 'Render final video'
    case 'edit.trim_edges': return 'Trim start and end'
    case 'render.bundle': return 'Make social versions'
    case 'edit.add_mask': return 'Mask selected area'
    case 'export.publish': return 'Export for platform'
    default: return cleanStageText(stage.rationale) || 'Apply workflow step'
  }
}

export interface AssetOption { id: string; name: string; transcribed: boolean }

/** One parameter input, rendered from its manifest summary: a list for an enum, the project's clips for `asset`
 * (with [Import media] when there are none), timeline clips for `clip` (greyed when empty), else text. */
export function RecipeParamField({ param, value, running, onChange, assetOptions, clipOptions = [], hasProject = true }: {
  param: RecipeParam
  value: string
  running: boolean
  onChange: (v: string) => void
  assetOptions: AssetOption[]
  clipOptions?: TimelineClipOption[]
  hasProject?: boolean
}) {
  const isClip = param.name === 'clip' && !(param.enum && param.enum.length > 0)
  const answer = useControl(
    isClip ? 'recipe-param-clip' : 'recipe-param',
    isClip
      ? { 'project.none': !hasProject, 'drawers.timeline-empty': clipOptions.length === 0, 'operation.running': running }
      : { 'operation.running': running },
  )
  const label = paramLabel(param.name)
  const empty = param.required && !value.trim()
  const hint = param.description ? <span className="rc-param-hint">{param.description}</span> : null
  const title = (
    <span className="dr-field__label">
      {label}{param.required && <span className="rc-req"> *</span>}
      {!param.required && param.default != null && <span className="dr-val"> default {String(param.default)}</span>}
    </span>
  )
  if (param.enum && param.enum.length > 0) {
    return (
      <div className="dr-field" data-cut-recipe-param={param.name}>
        {title}
        <Select
          aria-label={label} data-cut-recipe-param-input={param.name} value={value} availability={answer}
          options={param.enum.map((opt) => ({ value: opt, label: recipeOptionLabel(param.name, opt) }))}
          onChange={(v) => onChange(v)}
        />
        {hint}
      </div>
    )
  }
  if (param.name === 'asset') {
    if (assetOptions.length === 0) {
      return (
        <div className="dr-field" data-cut-recipe-param={param.name}>
          {title}
          <Button variant="cut" data-cut-action="recipe-import" onClick={() => document.dispatchEvent(new CustomEvent('cut:open-import'))}>Import media</Button>
          {hint}
        </div>
      )
    }
    return (
      <div className="dr-field" data-cut-recipe-param={param.name}>
        {title}
        <Select
          aria-label={label} data-cut-recipe-param-input={param.name} value={value} availability={answer}
          options={assetOptions.map((o) => ({ value: o.id, label: `${o.name}${o.transcribed ? '' : ' — not transcribed yet'}` }))}
          onChange={(v) => onChange(v)}
        />
        {hint}
      </div>
    )
  }
  if (isClip) {
    const allowsFreeText = param.type === 'string'
    return (
      <div className="dr-field" data-cut-recipe-param={param.name}>
        {title}
        <Select
          aria-label={label}
          data-cut-recipe-param-input={param.name}
          value={value}
          valueLabel={allowsFreeText && value ? value : undefined}
          placeholder="Choose a clip"
          availability={answer}
          reasonPlace="inline"
          options={clipOptions.map((o) => ({ value: o.id, label: o.label }))}
          onChange={(v) => onChange(v)}
        />
        {hint}
      </div>
    )
  }
  const numeric = param.type === 'integer' || param.type === 'number'
  return (
    <div className="dr-field" data-cut-recipe-param={param.name}>
      {title}
      <TextField
        aria-label={label}
        data-cut-recipe-param-input={param.name}
        inputMode={numeric ? 'decimal' : undefined}
        variant={numeric ? 'mono' : 'default'}
        value={value}
        invalid={empty}
        availability={answer}
        onChange={(e) => onChange(e.target.value)}
      />
      {hint}
    </div>
  )
}

export function RecipeStages({ manifest }: { manifest: RecipeManifest }) {
  return (
    <>
      <div className="rc-stages" data-cut-recipe-stages-list>
        <div className="rc-stages-head">What will happen</div>
        {manifest.stages.map((s, i) => (
          <div className="rc-stage" key={s.id} data-cut-recipe-stage={s.id}>
            <span className="rc-stage-n">{i + 1}</span>
            <div className="rc-stage-main">
              <span className="rc-stage-title">{stageTitle(s)}</span>
              {s.rationale && <span className="rc-stage-why">{cleanStageText(s.rationale)}</span>}
              {gateLabel(s.gate) && <span className="rc-stage-gate" data-cut-recipe-stage-gate><Icon name="qc" size={14} /> checked after this step</span>}
            </div>
          </div>
        ))}
      </div>
      <Disclosure title="Details" variant="details" data-cut-recipe-technical-toggle containerProps={{ 'data-cut-recipe-technical': '' }}>
        <div className="rc-technical-list">
          {manifest.stages.map((s, i) => {
            const g = gateLabel(s.gate)
            return (
              <div className="rc-op" key={s.id} data-cut-recipe-technical-stage={s.id}>
                <span className="rc-op-n">{i + 1}</span>
                <div className="rc-op-main">
                  <span className="rc-op-verb">{s.verb}</span>
                  {g && <span className="rc-op-gate"><Icon name="qc" size={14} /> {g}</span>}
                </div>
              </div>
            )
          })}
        </div>
      </Disclosure>
    </>
  )
}

export function RecipePlan({ plan }: { plan: RecipeDryRun }) {
  return (
    <div className="rc-plan" data-cut-recipe-plan data-cut-recipe-plan-status={plan.status}>
      <div className="rc-plan-head" data-cut-recipe-plan-head>
        <Icon name="pending" size={14} tone="brand" />
        Preview only: {plan.stages.length} step{plan.stages.length === 1 ? '' : 's'}, nothing changed yet.
      </div>
      {plan.stages.map((s, i) => {
        const a = argsLabel(s.args)
        return (
          <div className="rc-op" key={s.id} data-cut-recipe-plan-op={s.id}>
            <span className="rc-op-n">{i + 1}</span>
            <div className="rc-op-main">
              <span className="rc-op-title">{stageTitle(s)}</span>
              {s.rationale && <span className="rc-op-args">{cleanStageText(s.rationale)}</span>}
              {gateLabel(s.gate) && <span className="rc-op-gate"><Icon name="qc" size={14} /> checked after this step</span>}
              {a && (
                <Disclosure title="Details" variant="details" data-cut-recipe-plan-technical-toggle={s.id} containerProps={{ 'data-cut-recipe-plan-technical': s.id }}>
                  <span className="rc-op-args">{s.verb} · {a}</span>
                </Disclosure>
              )}
            </div>
          </div>
        )
      })}
    </div>
  )
}

export function RecipeReportView({ report, restored, onRestore, onInspect }: { report: RecipeReport; restored: boolean; onRestore: () => void; onInspect: () => void }) {
  const restoreAnswer = useControl('recipe-restore', { 'drawers.no-restore-point': !report.checkpoint })
  return (
    <div className="rc-report" data-cut-recipe-report data-cut-recipe-status={report.status}>
      <Notice tone={report.status === 'completed' ? 'success' : 'warning'} live="off" data-cut-recipe-summary>{recipeSummaryText(report.summary_line)}</Notice>

      {report.changed && (report.changed.ops ?? 0) > 0 && (
        <div className="rc-changed" data-cut-recipe-changed>
          {report.changed.ops} timeline change{report.changed.ops === 1 ? '' : 's'}
          {report.changed.duration_delta_ms != null && report.changed.duration_delta_ms !== 0 && (
            <> · {report.changed.duration_delta_ms > 0 ? '+' : ''}{(report.changed.duration_delta_ms / 1000).toFixed(1)}s</>
          )}
        </div>
      )}

      <div className="rc-stage-results" data-cut-recipe-stage-results>
        {report.stage_results.map((sr, i) => {
          const gatePass = sr.gate ? sr.gate.pass : null
          return (
            <div className={`rc-op rc-op--result ${sr.ok ? '' : 'rc-op--fail'}`} key={sr.id} data-cut-recipe-result={sr.id} data-cut-recipe-result-ok={String(sr.ok)}>
              <span className="rc-op-n">
                {sr.ok ? <Icon name="check" size={14} tone="success" /> : <Icon name="error" size={14} tone="danger" />}
              </span>
              <div className="rc-op-main">
                <span className="rc-op-title">{stageTitle(sr)}</span>
                {sr.op_ids.length > 0 && <span className="rc-op-args">{sr.op_ids.length} timeline change{sr.op_ids.length === 1 ? '' : 's'}</span>}
                {gatePass != null && (
                  <span className={`rc-op-gate ${gatePass ? 'rc-op-gate--pass' : 'rc-op-gate--fail'}`} data-cut-recipe-result-gate={String(gatePass)}>
                    <Icon name={gatePass ? 'check' : 'warning'} size={14} tone={gatePass ? 'success' : 'warn'} />
                    check {gatePass ? 'passed' : 'failed'}
                  </span>
                )}
                {sr.error && <span className="rc-op-err">{humanFailureMessage(sr.error, 'This step did not finish')}</span>}
              </div>
              {i === report.stages_run - 1 && !report.status.startsWith('completed') && <span className="rc-op-stop">stopped</span>}
            </div>
          )
        })}
      </div>

      <div className="rc-report-actions">
        {!restored && (
          <Button variant="quiet" availability={restoreAnswer} data-cut-recipe-restore data-cut-action="recipe-restore" onClick={onRestore}>Restore (undo run)</Button>
        )}
        {restored && <span className="rc-restored" data-cut-recipe-restored><Icon name="undo" size={14} /> Restored to before the recipe.</span>}
        <Button variant="quiet" className="rc-inspect" data-cut-recipe-inspect onClick={onInspect}>Review details</Button>
      </div>
    </div>
  )
}

export function BackButton({ onBack }: { onBack: () => void }) {
  return <IconButton size="sm" label="Back to recipes" icon={<Icon name="chevronLeft" size={16} />} data-cut-recipes-back onClick={onBack} />
}
