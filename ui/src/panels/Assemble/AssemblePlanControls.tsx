import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import { NumberField, Select, TextArea, TextField } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import type {
  ApplyState,
  RepurposeRequest,
  ReviewedPlan,
  ScriptRequest,
  ShortsMaterialization,
  ShortsRequest,
} from './assemblePlanModel'

function clampAssembleNumber(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value))
}

/** Read decimal text the way a person types it (`0.` is a number in progress). The shared number field
 * keeps its own draft; this stays exported for the published numeric-input test. */
export function assembleNumericDraft(text: string, min: number, max: number, integer = false): number | null {
  if (!/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(text)) return null
  const value = Number(text)
  return Number.isFinite(value) && (!integer || Number.isInteger(value)) ? clampAssembleNumber(value, min, max) : null
}

export interface AssemblePlanControlsProps {
  mode: 'shorts' | 'repurpose' | 'from_script'
  busy: boolean
  effectiveAsset: string
  /** The chosen source has a transcript (an unknown asset counts as transcribed: never a false grey). */
  sourceTranscribed: boolean
  count: number
  targetS: number
  prompt: string
  script: string
  minScore: number
  aspect: '9:16' | '1:1' | '4:5' | '16:9'
  shortsPlan: (ReviewedPlan<ShortsRequest> & { materialization: ShortsMaterialization }) | null
  repurposePlan: ReviewedPlan<RepurposeRequest> | null
  scriptPlan: ReviewedPlan<ScriptRequest> | null
  applyState: ApplyState
  onCount: (value: number) => void
  onTargetS: (value: number) => void
  onPrompt: (value: string) => void
  onScript: (value: string) => void
  onMinScore: (value: number) => void
  onAspect: (value: '9:16' | '1:1' | '4:5' | '16:9') => void
  onRunShorts: () => void
  onRunRepurpose: () => void
  onRunFromScript: () => void
  onApplyShorts: () => void
  onApplyRepurpose: () => void
  onApplyFromScript: () => void
}

function ApplyPlanControl({ mode, state, formatMismatch, facts, onApply }: {
  mode: 'shorts' | 'repurpose' | 'from_script'
  state: ApplyState
  formatMismatch: boolean
  facts?: string
  onApply: () => void
}) {
  const applying = state === 'applying'
  const applied = state === 'applied'
  const answer = useControl('assemble-apply', { 'drawers.plan-added': applied, 'drawers.plan-format': formatMismatch })
  return (
    <div className="as-apply" data-cut-assemble-apply-state={state}>
      <Button variant="primary" data-cut-assemble-apply={mode} data-cut-action="assemble-apply" availability={answer} busy={applying} onClick={onApply}>
        {applying ? 'Adding to timeline…' : applied ? 'Added to timeline' : 'Add reviewed plan to timeline'}
      </Button>
      {facts ? <p className="dr-note" data-cut-assemble-apply-reason>{facts}</p>
        : applied ? <p className="dr-note" data-cut-assemble-apply-result>Added as one editable timeline action. One Undo removes the complete Assemble result.</p>
          : <p className="dr-note" data-cut-assemble-apply-ready>Applies the reviewed plan as one editable timeline action. One Undo removes it.</p>}
    </div>
  )
}

/** Find / Match: waits for a transcript on the chosen source, and for a script in the script mode. */
function RunButton({ busy, busyLabel, label, icon, sourceTranscribed, scriptEmpty, planned, onRun }: {
  busy: boolean
  busyLabel: string
  label: string
  icon: 'effect' | 'split' | 'text'
  sourceTranscribed: boolean
  scriptEmpty?: boolean
  /** A plan is on screen: its Add button is the form's one primary action. */
  planned: boolean
  onRun: () => void
}) {
  const answer = useControl('assemble-run', { 'transcript.none': !sourceTranscribed, 'drawers.script-empty': Boolean(scriptEmpty) })
  return (
    <Button variant={planned ? 'secondary' : 'primary'} data-cut-assemble-run data-cut-action="assemble-run" availability={answer} busy={busy} icon={busy ? undefined : <Icon name={icon} size={14} tone="brand" />} reasonPlace="inline" onClick={onRun}>
      {busy ? busyLabel : label}
    </Button>
  )
}

const mismatchFacts = (plan: { materialization: ShortsMaterialization }): string | undefined => (
  plan.materialization.eligible || !plan.materialization.required_aspect ? undefined
    : `This plan needs a ${plan.materialization.required_aspect} project. This project is ${plan.materialization.project_aspect}.`
)

/** Planner inputs and explicit Apply controls stay outside the drawer shell. */
export function AssemblePlanControls(props: AssemblePlanControlsProps) {
  const countAnswer = useControl('assemble-count', {})
  const lengthAnswer = useControl('assemble-length', {})
  const aspectAnswer = useControl('assemble-aspect', {})
  const promptAnswer = useControl('assemble-prompt', {})
  const scriptAnswer = useControl('assemble-script', {})
  const minAnswer = useControl('assemble-minscore', {})
  // The count is a whole number (the engine takes an integer): the field's `integer` mode previews the whole part of a
  // typed fraction and shows the error text while the draft is a fraction.
  const countField = (
    <NumberField label="How many" data-cut-assemble-count value={props.count} min={1} max={50} step={1} integer errorText="Enter a whole number."
      availability={countAnswer} onPreview={props.onCount} onCommit={props.onCount} />
  )
  if (props.mode === 'shorts') {
    const plan = props.shortsPlan
    return <>
      <div className="dr-row">
        {countField}
        <NumberField label="Length (s)" data-cut-assemble-target value={props.targetS} min={3} max={600} step={1} precision={2}
          availability={lengthAnswer} onPreview={props.onTargetS} onCommit={props.onTargetS} />
        <Select
          label="Aspect" data-cut-assemble-aspect value={props.aspect} availability={aspectAnswer}
          options={[{ value: '9:16', label: '9:16' }, { value: '1:1', label: '1:1' }, { value: '4:5', label: '4:5' }, { value: '16:9', label: '16:9' }]}
          onChange={(value) => props.onAspect(value as typeof props.aspect)}
        />
      </div>
      <RunButton busy={props.busy} busyLabel="Finding ranges…" label="Find short-worthy ranges" icon="effect" sourceTranscribed={props.sourceTranscribed} planned={plan !== null} onRun={props.onRunShorts} />
      <p className="dr-note">Ranks the best moments by engagement and plans a {props.aspect} crop plus transcript captions. Review the ranges, then apply one eligible plan as an editable timeline action.</p>
      {plan && (!plan.materialization.eligible || plan.binding.selected_ranges.length > 0) && (
        <ApplyPlanControl mode="shorts" state={props.applyState} formatMismatch={!plan.materialization.eligible} facts={mismatchFacts(plan)} onApply={props.onApplyShorts} />
      )}
    </>
  }
  if (props.mode === 'repurpose') {
    const plan = props.repurposePlan
    return <>
      <div className="dr-row">
        {countField}
        <NumberField label="Target length (s)" data-cut-assemble-target value={props.targetS} min={3} max={600} step={1} precision={2}
          availability={lengthAnswer} onPreview={props.onTargetS} onCommit={props.onTargetS} />
      </div>
      <TextField prose label="Theme / keywords (optional)" data-cut-assemble-prompt placeholder="e.g. product demo highlights" value={props.prompt}
        availability={promptAnswer} onChange={(e) => props.onPrompt(e.target.value)} />
      <RunButton busy={props.busy} busyLabel="Finding…" label="Find best moments" icon="split" sourceTranscribed={props.sourceTranscribed} planned={plan !== null} onRun={props.onRunRepurpose} />
      {plan && plan.binding.selected_ranges.length > 0 && (
        <ApplyPlanControl mode="repurpose" state={props.applyState} formatMismatch={false} onApply={props.onApplyRepurpose} />
      )}
    </>
  }
  const plan = props.scriptPlan
  return <>
    <TextArea prose label="Script (one talking point per line)" rows={5} data-cut-assemble-script availability={scriptAnswer}
      placeholder={'Welcome to the demo\nHere is the main feature\nAnd how to get started'} value={props.script}
      onChange={(e) => props.onScript(e.target.value)} />
    <NumberField label="Min match (0–1)" data-cut-assemble-minscore value={props.minScore} min={0} max={1} step={0.05} precision={2}
      availability={minAnswer} onPreview={props.onMinScore} onCommit={props.onMinScore} />
    <RunButton busy={props.busy} busyLabel="Matching…" label="Match script to footage" icon="text" sourceTranscribed={props.sourceTranscribed} scriptEmpty={!props.script.trim()} planned={plan !== null} onRun={props.onRunFromScript} />
    {plan && plan.binding.selected_ranges.length > 0 && (
      <ApplyPlanControl mode="from_script" state={props.applyState} formatMismatch={false} onApply={props.onApplyFromScript} />
    )}
  </>
}
