// topbar/RenderQueueModal — BATCH DELIVERY surface (render.queue), the
// Batch render queue. Role: let the user stack
// N deliveries — each its own output file + quality preset + format/aspect — and
// fire ONE render.queue that runs them SEQUENTIALLY through the same render.final
// path (job + segmented encode + auto verify.checks → RenderReceipt). The queue is
// itself a background job (queue_id); the app owner polls jobs.status{job_id: queue_id} for overall
// progress + per-entry state as each delivery completes. render.queue is a pure
// delivery orchestrator: it records NO op and makes NO timeline mutation, so this is
// a display-only surface (nothing to undo). Honest degradation: a bad entry (unknown
// key / bad enum) fails the WHOLE queue UP FRONT via a per-entry dry_run — we show
// the engine's message verbatim.
//
// Callers: topbar (Export menu → "Render queue / batch…"). Deps: lib/client
// (render.queue + jobs.status), icons, renderqueue.css.

import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb, type VerbArgs } from '../lib/client'
import { messageWithNextStep } from '../lib/jobFailureText'
import { outputDirectoryForPath } from '../lib/exportDestination'
import { Availability, availabilitySentence, useAvailability, AvailabilityGroup, ReasonLine, useControl } from '../lib/availability'
import { mediaBasename } from '../lib/mediaPath'
import { pickRenderOutput } from '../lib/tauri'
import { openVideoToolsSettings } from '../lib/videoToolsSetup'
import { Icon } from '../icons'
import { Button, IconButton } from '../ds/controls/index'
import { Dialog } from '../ds/overlays/index'
import { Notice, Progress, toast } from '../ds/feedback/index'
import type { VideoPreflightStatus } from './videoPreflight'
import { type RenderQueueOwner, type RenderQueueRow, newRenderQueueRow } from './useRenderQueueOwner'
import './renderqueue.css'
import { Select } from '../ds/inputs/index'
import { useHint } from '../components/Hint'

/** render.final quality tiers + reframe aspects (schema enums; mirror topbar). */
const PRESETS = ['draft', 'standard', 'high'] as const
type Preset = (typeof PRESETS)[number]
const ASPECTS = ['project', '16:9', '9:16', '1:1', '4:5'] as const
type Aspect = (typeof ASPECTS)[number]

function presetFromInput(value: string, fallback: Preset): Preset {
  for (const option of PRESETS) {
    if (option === value) return option
  }
  return fallback
}

function aspectFromInput(value: string, fallback: Aspect): Aspect {
  for (const option of ASPECTS) {
    if (option === value) return option
  }
  return fallback
}

/** One queue ROW in the form (the editable shape; mapped to a render.final arg
 * subset on submit). output is optional — empty = the engine's default
 * <project>/exports/<render_id> path. */
type Row = RenderQueueRow

function duplicateOutputPaths(rows: Row[]): string | null {
  const seen = new Set<string>()
  for (const row of rows) {
    const raw = row.output.trim()
    if (!raw) continue
    const normalized = raw.replace(/\\/g, '/').replace(/\/+/g, '/').toLowerCase()
    if (seen.has(normalized)) return raw
    seen.add(normalized)
  }
  return null
}

/** Which output rule the rows break, first that holds (the Start button greys with its sentence; nothing is checked after the click). */
function outputProblem(rows: Row[]): 'duplicate' | 'partial' | 'folders' | null {
  if (duplicateOutputPaths(rows)) return 'duplicate'
  const explicit = rows.filter((row) => row.output.trim()).length
  if (explicit > 0 && explicit < rows.length) return 'partial'
  const dirs = new Set(rows
    .map((row) => row.output.trim())
    .filter(Boolean)
    .map(outputDirectoryForPath)
    .filter((dir): dir is string => !!dir)
    .map((dir) => dir.replace(/\\/g, '/').toLowerCase()))
  return dirs.size > 1 ? 'folders' : null
}

/** The words of a queue entry's state (the engine's state names are not for the person). */
function stateWords(state: string | undefined, done: boolean): string {
  const value = state ?? (done ? 'done' : 'pending')
  if (value === 'pending' || value === 'queued') return 'Waiting'
  if (value === 'running') return 'Rendering'
  if (value === 'done') return 'Done'
  if (value === 'failed') return 'Failed'
  return value.charAt(0).toUpperCase() + value.slice(1)
}

export interface RenderQueueModalProps {
  onClose: () => void
  onPreflight: (actionLabel: string, action: () => Promise<void>, onCancel: () => void, isActive: () => boolean) => Promise<VideoPreflightStatus>
  owner: RenderQueueOwner
  /** The video tools are missing (the doctor says so): Start greys with the step to install them. */
  videoToolsMissing?: boolean
  /** The project size is odd: a row at the project size cannot be rendered. */
  oddProjectSize?: boolean
}

/** The dialog's content, without the dialog: unit tests draw it directly (the dialog is drawn in the layer root and has no server markup). */
export function RenderQueueContent({ onClose, onPreflight, owner, videoToolsMissing = false, oddProjectSize = false }: RenderQueueModalProps) {
  const { rows, phase, error: err, admitted, progress, result: queue } = owner.state
  const queueId = admitted?.id ?? null
  const outputAvailability = useAvailability('shell.desktop')
  const [pickerNote, setPickerNote] = useState<string | null>(null)
  const cancelled = useRef(false)
  const submitting = useRef(false)
  const [checking, setChecking] = useState(false)
  const [awaitingWarning, setAwaitingWarning] = useState(false)

  useEffect(() => {
    cancelled.current = false
    return () => { cancelled.current = true }
  }, [])

  const releasePreflight = useCallback(() => {
    submitting.current = false
    if (cancelled.current) return
    setChecking(false)
    setAwaitingWarning(false)
  }, [])

  const setRow = (i: number, patch: Partial<Row>) => {
    if (submitting.current) return
    owner.setRows((rs) => rs.map((r, k) => (k === i ? { ...r, ...patch } : r)))
  }
  const addRow = () => {
    if (submitting.current) return
    owner.setRows((rs) => [...rs, newRenderQueueRow()])
  }
  const removeRow = (i: number) => {
    if (submitting.current) return
    owner.setRows((rs) => (rs.length <= 1 ? rs : rs.filter((_, k) => k !== i)))
  }
  const chooseOutput = async (i: number) => {
    if (submitting.current) return
    setPickerNote(null)
    if (outputAvailability.state === 'absent') {
      setPickerNote(availabilitySentence('shell.desktop'))
      return
    }
    const epoch = owner.intentEpoch()
    try {
      const path = await pickRenderOutput()
      if (cancelled.current || !owner.intentCurrent(epoch) || submitting.current) return
      if (path) setRow(i, { output: path })
    } catch {
      if (!cancelled.current && owner.intentCurrent(epoch)) setPickerNote('Could not choose an output file. Try again.')
    }
  }

  // Map the form rows → render.final arg subsets. 'project' aspect omits the arg (a
  // normal full render); a non-default output sets render.final's path (via `output`).
  const buildJobs = useCallback((): VerbArgs['render.queue']['jobs'] =>
    rows.map((r) => ({
      preset: r.preset,
      ...(r.aspect !== 'project' ? { aspect: r.aspect } : {}),
      ...(r.output.trim() ? { output: r.output.trim() } : {}),
    })), [rows])

  const submit = useCallback(async () => {
    if (submitting.current || phase !== 'form') return
    owner.setFormError(null)
    try {
      // The Start button is greyed with its sentence for these cases; this is only the guard for a route that does not use the button.
      if (outputProblem(rows)) return
      const jobs = buildJobs()
      const explicitPath = rows.find((row) => row.output.trim())?.output.trim()
      const epoch = owner.intentEpoch()
      submitting.current = true
      setChecking(true)
      const preflightStatus = await onPreflight('rendering queued deliveries', async () => {
        if (cancelled.current || !owner.intentCurrent(epoch)) return
        setChecking(false)
        setAwaitingWarning(false)
        await owner.submit(jobs, explicitPath, epoch)
        releasePreflight()
      }, releasePreflight, () => !cancelled.current)
      if (preflightStatus === 'warning') {
        if (!cancelled.current && submitting.current) { setChecking(false); setAwaitingWarning(true) }
      } else {
        releasePreflight()
        if (preflightStatus === 'blocked') owner.setFormError('Install FFmpeg before rendering queued deliveries.')
      }
    } catch (e) {
      releasePreflight()
      owner.setFormError(e instanceof Error ? e.message : String(e))
    }
  }, [buildJobs, onPreflight, owner, phase, releasePreflight, rows])

  const pct = Math.round(progress * 100)
  const entries = queue?.jobs ?? []
  const problem = outputProblem(rows)
  const [stopping, setStopping] = useState(false)
  const stopQueue = async () => {
    if (!queueId || stopping) return
    setStopping(true)
    try {
      const r = await callVerb('jobs.cancel', { job_id: queueId })
      if (!r.ok) toast.show({ tone: 'error', title: 'The queue could not be stopped.', text: messageWithNextStep(r.error, 'The program did not say why.'), key: 'render-queue-stop' })
    } catch {
      toast.show({ tone: 'error', title: 'The queue could not be stopped.', text: 'The program could not be reached.', key: 'render-queue-stop' })
    } finally {
      setStopping(false)
    }
  }
  const doneButton = (
    <Button variant="primary" data-cut-render-queue-done-close onClick={() => { owner.acknowledge(); onClose() }}>Done</Button>
  )
  const phaseWords = phase === 'done' ? 'Queue complete' : phase === 'status_unknown' ? 'Checking the render queue again…'
    : phase === 'submitting' ? 'Starting the render queue…' : 'Rendering deliveries…'

  return (
    <>
      {owner.foreign && (
        <div className="rq-error" data-cut-render-queue-owner-other>
          <AvailabilityGroup id="render-queue-owner" conditions={{ 'topbar.queue-other-project': owner.foreign }} blocked="replace" />
        </div>
      )}

      {!owner.foreign && phase === 'form' && (
        <div className="rq-form" data-cut-render-queue-form>
          <AvailabilityGroup
            id="render-queue-form"
            conditions={{ 'topbar.queue-checking': checking, 'topbar.queue-warning': awaitingWarning }}
            blocked="grey"
            linePlace="end"
          >
            <div className="rq-fields" data-cut-render-queue-fields>
              <div className="rq-rows">
                {rows.map((r, i) => (
                  <QueueRow
                    key={i}
                    index={i}
                    row={r}
                    onlyOne={rows.length <= 1}
                    onPick={() => void chooseOutput(i)}
                    onClear={() => setRow(i, { output: '' })}
                    onPreset={(value) => setRow(i, { preset: presetFromInput(value, r.preset) })}
                    onAspect={(value) => setRow(i, { aspect: aspectFromInput(value, r.aspect) })}
                    onRemove={() => removeRow(i)}
                  />
                ))}
              </div>
              {pickerNote && <p className="rq-note" data-cut-render-queue-note>{pickerNote}</p>}
              {err && <Notice tone="error" live="assertive" className="rq-form-error" data-cut-render-queue-form-error>{err}</Notice>}
              <Button icon={<Icon name="plus" size={14} />} className="rq-add" data-cut-render-queue-add onClick={addRow}>
                Add a delivery
              </Button>
              <div className="rq-actions">
                <span className="rq-count" data-cut-render-queue-count={rows.length}>{rows.length} deliveries · rendered one after another</span>
                <StartButton
                  problem={problem}
                  checking={checking}
                  videoToolsMissing={videoToolsMissing}
                  oddSize={oddProjectSize && rows.some((row) => row.aspect === 'project')}
                  onInstall={() => { onClose(); openVideoToolsSettings() }}
                  onStart={() => void submit()}
                />
              </div>
            </div>
          </AvailabilityGroup>
        </div>
      )}

      {!owner.foreign && (phase === 'running' || phase === 'status_unknown' || phase === 'submitting' || phase === 'done') && (
        <div className="rq-progress" data-cut-render-queue-progress={phase}>
          <Progress
            value={pct}
            tone={phase === 'done' ? 'done' : 'running'}
            label={phaseWords}
            data-cut-render-queue-pct={pct}
          />
          <ul className="rq-list" data-cut-render-queue-list>
            {entries.length > 0
              ? entries.map((e, k) => (
                  <li className="rq-item" data-cut-render-queue-item={e.idx ?? k} key={e.idx ?? k}>
                    <span className="rq-item-n">{(e.idx ?? k) + 1}</span>
                    <span className="rq-item-out">{e.output ? mediaBasename(e.output) : `exports/${e.job_id ?? 'pending'}`}</span>
                    <span className={`rq-item-state rq-item-state--${e.state ?? 'pending'}`}>{stateWords(e.state, phase === 'done')}</span>
                  </li>
                ))
              : <li className="rq-item rq-item--empty">Starting…</li>}
          </ul>
          {phase !== 'done' && queueId && (
            <div className="rq-actions">
              <Button data-cut-render-queue-stop busy={stopping} onClick={() => void stopQueue()}>Stop queue</Button>
            </div>
          )}
          {phase === 'done' && (
            <div className="rq-actions">
              <span className="rq-count" data-cut-render-queue-done>View finished exports in Review &gt; Render history &amp; checks.</span>
              {doneButton}
            </div>
          )}
        </div>
      )}

      {!owner.foreign && phase === 'cancelled' && (
        <div className="rq-progress" data-cut-render-queue-progress={phase}>
          <Notice tone="neutral">Render queue cancelled.</Notice>
          <div className="rq-actions">{doneButton}</div>
        </div>
      )}

      {!owner.foreign && (phase === 'error' || phase === 'submit_unknown') && (
        <div className="rq-error" data-cut-render-queue-error>
          <Notice tone="error" live="assertive">{err}</Notice>
          <div className="rq-actions">
            <Button data-cut-render-queue-error-back onClick={owner.acknowledge}>{phase === 'submit_unknown' ? 'Start another queue' : 'Back'}</Button>
            <Button variant="primary" data-cut-render-queue-error-close onClick={onClose}>Close</Button>
          </div>
        </div>
      )}
    </>
  )
}

/** The dialog: the shared Dialog around the content. */
export default function RenderQueueModal(props: RenderQueueModalProps) {
  return (
    <Dialog
      title="Render queue"
      description="Several versions, one after another."
      size="lg"
      className="rq-modal"
      data-cut-render-queue
      closeProps={{ 'data-cut-render-queue-close': '' }}
      onClose={() => props.onClose()}
    >
      <RenderQueueContent {...props} />
    </Dialog>
  )
}

/** The Start button: greyed with the first sentence that holds, shown on the line beside it; busy while the check runs. */
function StartButton({ problem, checking, videoToolsMissing, oddSize, onInstall, onStart }: {
  problem: 'duplicate' | 'partial' | 'folders' | null
  checking: boolean
  videoToolsMissing: boolean
  oddSize: boolean
  onInstall: () => void
  onStart: () => void
}) {
  const answer = useControl('render-queue-start', {
    'topbar.queue-duplicate-output': problem === 'duplicate',
    'topbar.queue-partial-output': problem === 'partial',
    'topbar.queue-split-folders': problem === 'folders',
    'tools.video-missing': videoToolsMissing,
    'export.odd-size': oddSize,
  })
  return (
    <>
      {answer.state !== 'ready' && !answer.group && <ReasonLine answer={answer} id="cut-render-queue-start-reason" onNext={answer.rule === 'tools.video-missing' ? onInstall : undefined} />}
      <Button
        variant="primary"
        data-cut-action="render-queue-start"
        data-cut-render-queue-start
        availability={answer}
        busy={checking}
        onClick={onStart}
      >
        Render queue
      </Button>
    </>
  )
}

interface QueueRowProps {
  index: number
  row: Row
  onlyOne: boolean
  onPick: () => void
  onClear: () => void
  onPreset: (value: string) => void
  onAspect: (value: string) => void
  onRemove: () => void
}

/** One delivery row. Its controls use ONE id per kind; the row number stays in its own data-cut-* attribute. */
function QueueRow({ index: i, row: r, onlyOne, onPick, onClear, onPreset, onAspect, onRemove }: QueueRowProps) {
  const hint1 = useHint('Quality tier')
  const hint2 = useHint('Delivery format — non-project values reframe this delivery (subject-aware crop)')
  const removeAnswer = useControl('render-queue-remove', { 'topbar.queue-last-delivery': onlyOne })
  // Inside the greyed form group these take the group's answer; outside it they are ready.
  const presetAnswer = useControl('render-queue-preset', {})
  const aspectAnswer = useControl('render-queue-aspect', {})
  return (
    <div className="rq-row" data-cut-render-queue-row={i}>
      <span className="rq-row-n">{i + 1}</span>
      <span className="rq-out" data-cut-render-queue-output={i}>{r.output ? mediaBasename(r.output) : 'Default exports folder'}</span>
      <Availability rule="shell.desktop">
        <IconButton
          size="sm"
          icon={<Icon name="save" size={14} />}
          label={`${r.output ? 'Change' : 'Choose'} output file for delivery ${i + 1}`}
          tooltip={r.output ? 'Change output file' : 'Choose output file'}
          data-cut-action="render-queue-output-pick"
          data-cut-render-queue-output-pick={i}
          onClick={onPick}
        />
      </Availability>
      {r.output && (
        <IconButton
          size="sm"
          icon={<Icon name="close" size={14} />}
          label={`Use the default exports folder for delivery ${i + 1}`}
          data-cut-action="render-queue-output-clear"
          data-cut-render-queue-output-clear={i}
          onClick={onClear}
        />
      )}
      <Select
        size="sm"
        className="rq-sel"
        aria-label={`Quality of delivery ${i + 1}`}
        data-cut-action="render-queue-preset"
        data-cut-render-queue-preset={i}
        value={r.preset}
        availability={presetAnswer}
        {...hint1.props}
        options={PRESETS.map((p) => ({ value: p, label: p === 'draft' ? 'Draft' : p === 'high' ? 'High' : 'Standard' }))}
        onChange={onPreset}
      />{hint1.node}
      <Select
        size="sm"
        className="rq-sel"
        aria-label={`Format of delivery ${i + 1}`}
        data-cut-action="render-queue-aspect"
        data-cut-render-queue-aspect={i}
        value={r.aspect}
        availability={aspectAnswer}
        {...hint2.props}
        options={ASPECTS.map((a) => ({ value: a, label: a === 'project' ? 'Project size' : a }))}
        onChange={onAspect}
      />{hint2.node}
      <IconButton
        size="sm"
        icon={<Icon name="close" size={14} />}
        label={`Remove delivery ${i + 1}`}
        tooltip="Remove this delivery"
        data-cut-action="render-queue-remove"
        data-cut-render-queue-remove={i}
        availability={removeAnswer}
        onClick={onRemove}
      />
    </div>
  )
}
