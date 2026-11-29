// panels/Review/QC.tsx — the QC tab: the read-only verify.* receipts that need
// NO render (verify.pacing/captions/delivery/brand), each shown as a pass/fail
// card with its measured numbers, and — where one exists — a one-click FIX verb
// (verify.captions → captions.reflow / captions.shift). This is the product's
// measure→fix loop made visual: run a check, read the numbers, fix, re-check.
// Pure analysis — pacing/delivery/captions take no args; brand needs a target
// aspect (the most common brand constraint), picked inline. Display-only: the
// verify verbs create no op; the fix verbs (reflow/shift) DO and surface as ops.
// Callers: Review/index.tsx. Deps: lib/client (callVerb + the verb types).

import { noTranscriptKind, noTranscriptSentence } from '../../lib/noTranscript'
import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb, type BrandCheckResult, type BrandKit, type Project } from '../../lib/client'
import { Icon } from '../../icons'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { announceReason } from '../../lib/availability/controlRegistry'
import { Badge, Button } from '../../ds/controls'
import { NumberField, Select, TextField } from '../../ds/inputs'
import { emptyPlace, openSurface } from './ReviewStart'
import { noBrandKit, noCaptions, paletteIsInvalid, PALETTE_ERROR, shiftIsInvalid, SHIFT_ERROR, sizesAreInvalid, SIZE_ERROR } from './reviewConditions'
import { Hint } from '../../components/Hint'

interface PacingResult { shot_count: number; internal_cuts: number; cuts_per_min: number; mean_shot_ms: number; duration_ms: number }
interface CaptionsResult { cue_count: number; pass: boolean; max_cps: number; mean_cps: number; violations: Record<string, unknown[]>; note?: string }
interface DeliveryResult { word_count: number; pass: boolean; wpm: number; articulation_wpm: number; filler_count: number; fillers_per_min: number; flags: Record<string, boolean>; note?: string }
interface BrandDraft {
  fonts: string
  colors: string
  position: '' | 'bottom' | 'top' | 'center'
  minSize: string
  maxSize: string
  aspect: string
}

/** FLAT verify.judge JOB result — the payload that lands in jobs.status.result.result
 *  (NOT the nested RenderReceipt.judge JudgeEnvelope the Render history & checks tab reads):
 *    completed → { render_id, status:'completed', verdict:'needs_review'|'pass'|'fail',
 *                  confidence:0.45, issues:1, receipt:'…/render_001.json' }
 *  `issues` here is a COUNT (number), not the per-issue array — the array lives in
 *  the receipt's judge.review.issues (shown, with seek links, on the Render history & checks tab).
 *  status discriminates completed | not_run | error; the degraded cases carry a
 *  human reason (engine uses `not_run_reason`; the task contract calls it `reason`
 *  — read both, since this surface never fabricates a verdict). */
interface JudgeJobResult {
  render_id?: string
  status?: 'completed' | 'not_run' | 'error' | string
  verdict?: 'pass' | 'fail' | 'needs_review'
  confidence?: number
  issues?: number
  reason?: string
  not_run_reason?: string
  receipt?: string
}

/** A measured number, or a plain dash when the engine did not send it (never NaN or a blank). */
const num = (value: unknown): string | number => (typeof value === 'number' && Number.isFinite(value) ? value : '–')

const BRAND_ASPECTS = ['16:9', '9:16', '1:1', '4:5'] as const

function reducedAspect(width = 16, height = 9): string {
  const gcd = (a: number, b: number): number => b === 0 ? a : gcd(b, a % b)
  const divisor = gcd(width, height) || 1
  return `${width / divisor}:${height / divisor}`
}

function brandDraft(brand: BrandKit | undefined, project: Project | null): BrandDraft {
  return {
    fonts: brand?.fonts?.join(', ') ?? '',
    colors: brand?.colors?.join(', ') ?? '',
    position: brand?.position ?? '',
    minSize: brand?.min_size?.toString() ?? '',
    maxSize: brand?.max_size?.toString() ?? '',
    aspect: brand?.aspect ?? reducedAspect(project?.settings.width, project?.settings.height),
  }
}

function splitList(value: string): string[] | undefined {
  const items = value.split(/[\n,]/).map((item) => item.trim()).filter(Boolean)
  return items.length > 0 ? items : undefined
}

function kitFromDraft(draft: BrandDraft): BrandKit {
  const minSize = draft.minSize.trim() === '' ? undefined : Number(draft.minSize)
  const maxSize = draft.maxSize.trim() === '' ? undefined : Number(draft.maxSize)
  return {
    fonts: splitList(draft.fonts),
    colors: splitList(draft.colors),
    position: draft.position || undefined,
    min_size: minSize,
    max_size: maxSize,
    aspect: draft.aspect.trim() || undefined,
  }
}

/** A run state: undefined = not run, null = errored, else the result. */
type Cell<T> = T | null | undefined

const JUDGE_JOB_STORAGE_KEY = 'shellx-cut:qc:judge-job'
interface PendingJudge { jobId: string; renderId: string; projectId: string }
const judgeStorageKey = (projectId: string) => `${JUDGE_JOB_STORAGE_KEY}:${projectId}`

function readPendingJudge(projectId: string): PendingJudge | null {
  if (!projectId) return null
  try {
    const value = JSON.parse(localStorage.getItem(judgeStorageKey(projectId)) ?? 'null') as Partial<PendingJudge> | null
    return value?.projectId === projectId && typeof value.jobId === 'string' && !!value.jobId
      && typeof value.renderId === 'string' && !!value.renderId
      ? value as PendingJudge : null
  } catch { return null }
}

export default function QC({ project, hasRender = false }: { project: Project | null; hasRender?: boolean }) {
  const projectId = project?.project_identity?.origin_path_sha256 ?? ''
  const [pacing, setPacing] = useState<Cell<PacingResult>>(undefined)
  const [captions, setCaptions] = useState<Cell<CaptionsResult>>(undefined)
  const [delivery, setDelivery] = useState<Cell<DeliveryResult>>(undefined)
  const [deliveryNote, setDeliveryNote] = useState<string | null>(null)
  const [brand, setBrand] = useState<Cell<BrandCheckResult>>(undefined)
  const [brandForm, setBrandForm] = useState<BrandDraft>(() => brandDraft(project?.brand, project))
  const [brandBusy, setBrandBusy] = useState(false)
  const [brandError, setBrandError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [shiftText, setShiftText] = useState('100')
  const [brandOpen, setBrandOpen] = useState(false)
  const [note, setNote] = useState<string | null>(null)
  // AI review (verify.judge) — async job: undefined = not run, null = no/garbled
  // response, else the flat job result. `judging` gates the button + busy card.
  const [judge, setJudge] = useState<Cell<JudgeJobResult>>(undefined)
  const [judging, setJudging] = useState(false)
  const judgeTimer = useRef<number | null>(null)

  const flash = (t: string) => { setNote(t); setTimeout(() => setNote(null), 4000) }

  const pollJudgeJob = useCallback((pending: PendingJudge, delayMs = 1000) => {
    if (judgeTimer.current) window.clearTimeout(judgeTimer.current)
    const poll = async () => {
      if (pending.projectId !== projectId) return
      const j = await callVerb('jobs.status', { job_id: pending.jobId })
      if (pending.projectId !== projectId) return
      if (j.ok && j.result) {
        if (j.result.job_id !== pending.jobId || j.result.kind !== 'judge') {
          setJudge({ status: 'error', reason: 'The pending AI review no longer matches this project.' })
          setJudging(false)
          localStorage.removeItem(judgeStorageKey(pending.projectId))
          return
        }
        const st = j.result.state
        if (st === 'done') {
          const result = j.result.result as JudgeJobResult | undefined
          setJudge(result?.render_id === pending.renderId ? result : {
            status: 'error', reason: 'The AI review result belongs to a different render.',
          })
          setJudging(false)
          localStorage.removeItem(judgeStorageKey(pending.projectId))
          return
        }
        if (st === 'failed') {
          setJudge({ status: 'error', reason: j.result.error?.message ?? 'judge job failed' })
          setJudging(false)
          localStorage.removeItem(judgeStorageKey(pending.projectId))
          return
        }
      }
      judgeTimer.current = window.setTimeout(() => void poll(), 1200)
    }
    judgeTimer.current = window.setTimeout(() => void poll(), delayMs)
  }, [projectId])

  const resumeJudgeJob = useCallback((pending: PendingJudge) => {
    setJudging(true)
    setJudge(undefined)
    pollJudgeJob(pending, 0)
  }, [pollJudgeJob])

  // A pending job is scoped to the immutable project identity and render. Clear
  // only the timer on unmount so remounting this project can resume its job.
  useEffect(() => {
    // Legacy job IDs carried no project identity and cannot be resumed safely.
    localStorage.removeItem(JUDGE_JOB_STORAGE_KEY)
    const pending = readPendingJudge(projectId)
    if (pending) resumeJudgeJob(pending)
    return () => { if (judgeTimer.current) window.clearTimeout(judgeTimer.current) }
  }, [projectId, resumeJudgeJob])

  // verify.judge → poll jobs.status (mirror Autopilot's loop exactly). Explicit
  // click only — NEVER auto-run: the judge spends a real subscription-CLI call.
  const runJudge = useCallback(async () => {
    if (judging) return
    if (!projectId) {
      // D54: a moment under a second (the project's identity is still being read): the click says why.
      announceReason({ state: 'busy', reason: 'Wait for the project to finish loading.' })
      return
    }
    setJudging(true)
    setJudge(undefined) // drop any prior verdict so the busy card shows
    const r = await callVerb('verify.judge', {})
    if (!r.ok || !r.result) {
      // Synchronous precondition (e.g. "no render receipts exist yet") — an honest
      // skip, not a verdict. Surface the engine's message + next step VERBATIM.
      const msg = r.error?.message ?? 'verify.judge failed'
      const sa = r.error?.suggested_action
      setJudge({ status: 'not_run', reason: sa ? `${msg} — ${sa}` : msg })
      setJudging(false)
      if (projectId) localStorage.removeItem(judgeStorageKey(projectId))
      return
    }
    const { job_id: jobId, render_id: renderId } = r.result as { job_id?: string; render_id?: string }
    if (!jobId || !renderId) {
      setJudge({ status: 'error', reason: 'The AI review did not return a bound project and render.' })
      setJudging(false)
      return
    }
    const pending = { jobId, renderId, projectId }
    localStorage.setItem(judgeStorageKey(projectId), JSON.stringify(pending))
    pollJudgeJob(pending, 1000)
  }, [judging, pollJudgeJob, projectId])

  // Run the three no-arg receipts together (each read-only, cheap, no render).
  const runChecks = useCallback(async () => {
    setBusy(true)
    try {
      const [p, c, d] = await Promise.all([
        callVerb('verify.pacing', {}),
        callVerb('verify.captions', {}),
        callVerb('verify.delivery', {}),
      ])
      setPacing(p.ok ? (p.result as PacingResult) : null)
      setCaptions(c.ok ? (c.result as CaptionsResult) : null)
      setDelivery(d.ok ? (d.result as DeliveryResult) : null)
      setDeliveryNote(noTranscriptKind(d.error) ? noTranscriptSentence(noTranscriptKind(d.error)!) : null)
    } catch {
      setPacing(null); setCaptions(null); setDelivery(null); setDeliveryNote(null)
    } finally {
      setBusy(false)
    }
  }, [])

  // Auto-run once when the tab mounts.
  useEffect(() => { void runChecks() }, [runChecks])

  const runBrand = useCallback(async () => {
    setBrandError(null)
    const r = await callVerb('verify.brand', {})
    if (r.ok) setBrand(r.result)
    else {
      setBrand(null)
      setBrandError([r.error?.message, r.error?.suggested_action].filter(Boolean).join(' · ') || 'Brand check failed')
    }
  }, [])

  const savedBrandKey = JSON.stringify(project?.brand ?? null)
  useEffect(() => {
    setBrandForm(brandDraft(project?.brand, project))
    if (project?.brand) void runBrand()
    else { setBrand(undefined); setBrandError(null) }
  }, [project?.name, project?.settings.width, project?.settings.height, savedBrandKey, runBrand])

  const updateBrand = <K extends keyof BrandDraft>(key: K, value: BrandDraft[K]) => {
    setBrandForm((current) => ({ ...current, [key]: value }))
  }

  const saveBrand = useCallback(async () => {
    if (!project || brandBusy) return
    setBrandBusy(true)
    setBrandError(null)
    try {
      const r = await callVerb('project.brand', {
        brand: kitFromDraft(brandForm),
        rationale: 'save project brand kit from Review Quality checks',
      })
      if (!r.ok) {
        setBrandError([r.error?.message, r.error?.cause].filter(Boolean).join(' · ') || 'Could not save brand kit')
        return
      }
      const saved = r.result?.brand
      setBrandForm(brandDraft(saved ?? undefined, project))
      flash('Brand kit saved')
      await runBrand()
    } finally {
      setBrandBusy(false)
    }
  }, [brandBusy, brandForm, project, runBrand])

  const clearBrand = useCallback(async () => {
    if (!project || brandBusy) return
    setBrandBusy(true)
    setBrandError(null)
    try {
      const r = await callVerb('project.brand', { clear: true, rationale: 'clear project brand kit from Review Quality checks' })
      if (!r.ok) {
        setBrandError([r.error?.message, r.error?.cause].filter(Boolean).join(' · ') || 'Could not clear brand kit')
        return
      }
      setBrand(undefined)
      setBrandForm(brandDraft(undefined, project))
      flash('Brand kit cleared')
    } finally {
      setBrandBusy(false)
    }
  }, [brandBusy, project])

  // verify.captions → captions.reflow (the fix), then re-check.
  const reflow = useCallback(async () => {
    const r = await callVerb('captions.reflow', {})
    if (r.ok) { const s = r.result as { extended: number; split: number; still_too_fast: number }; flash(`reflow: split ${s.split}, extended ${s.extended}, ${s.still_too_fast} still fast`) }
    else flash(`reflow: ${r.error?.code ?? 'failed'}`)
    await runChecks()
  }, [runChecks])

  const shift = useCallback(async () => {
    if (shiftIsInvalid(shiftText)) return // D62: the field already shows its error
    const shiftMs = Number(shiftText)
    const r = await callVerb('captions.shift', { offset_ms: shiftMs })
    flash(r.ok ? `shifted captions ${shiftMs > 0 ? '+' : ''}${shiftMs}ms` : `shift: ${r.error?.code ?? 'failed'}`)
    await runChecks()
  }, [shiftText, runChecks])

  // Greying (DECISIONS.md D53..D74): one hook call per control, answers from reviewConditions.
  const noKit = noBrandKit(project)
  const judgeAnswer = useControl('judge-run', { 'render.none-yet': !hasRender })
  const brandCheck = useControl('qc-brand', { 'review.no-brand-kit': noKit, 'review.brand-saving': brandBusy })
  const brandClear = useControl('qc-brand-clear', { 'review.no-brand-kit': noKit, 'review.brand-saving': brandBusy })
  const shiftInvalid = shiftIsInvalid(shiftText)
  const paletteInvalid = paletteIsInvalid(brandForm.colors)
  const sizesInvalid = sizesAreInvalid(brandForm.minSize, brandForm.maxSize)
  const editBrandKit = () => setBrandOpen(true)

  const vCount = (v?: Record<string, unknown[]>) => v ? Object.values(v).reduce((n, a) => n + (Array.isArray(a) ? a.length : 0), 0) : 0

  return (
    <div className="qc" data-cut-qc>
      <div className="qc__bar">
        <Button variant="cut" size="sm" data-cut-action="qc-run" busy={busy} icon={<Icon name="reset" size={14} />} onClick={() => void runChecks()}>
          {busy ? 'Checking' : 'Run quality checks'}
        </Button>
        {/* Visual review of the latest render (verify.judge). Async: the engine runs a
            subscription CLI on sampled frames, so it can take about a minute. */}
        <Button variant="secondary" size="sm" data-cut-action="judge-run" busy={judging} availability={judgeAnswer} icon={<Icon name="agent" size={14} />} onClick={() => void runJudge()}>
          {judging ? 'Reviewing' : 'Get visual review'}
        </Button>
        {note && <span className="qc__note" data-cut-qc-note>{note}</span>}
      </div>

      {(judging || judge !== undefined) && <JudgeCard judge={judge} busy={judging} />}

      {/* PACING: visual shot rhythm (measurement only) */}
      <QcCard title="Pacing" tag="Shot rhythm" verb="verify.pacing" pass={undefined} data="pacing">
        {pacing === null ? <Err /> : pacing === undefined ? <Dim /> : (
          <ul className="qc__metrics">
            <li>{num(pacing.shot_count)} shots · {num(pacing.internal_cuts)} cuts</li>
            <li>{num(pacing.cuts_per_min)}/min · mean shot {Number.isFinite(pacing.mean_shot_ms) ? `${(pacing.mean_shot_ms / 1000).toFixed(1)}s` : 'not measured'}</li>
          </ul>
        )}
      </QcCard>

      {/* CAPTIONS: timing against standards + the reflow/shift fixes (D57..D62) */}
      <QcCard title="Captions" tag="Caption timing" verb="verify.captions" pass={captions?.pass} data="captions">
        {captions === null ? <Err /> : captions === undefined ? <Dim /> : (
          <>
            <ul className="qc__metrics">
              <li>{num(captions.cue_count)} cues · max {num(captions.max_cps)} CPS · mean {num(captions.mean_cps)}</li>
              <li>{vCount(captions.violations)} violations{captions.note ? ` · ${captions.note}` : ''}</li>
            </ul>
            {/* D57..D59: no captions on the timeline: one sentence and its step instead of the fix controls */}
            <AvailabilityGroup
              id="review-captions"
              conditions={{ 'review.no-captions': noCaptions(captions) }}
              blocked="replace"
              renderEmpty={(answer, line) => emptyPlace(answer, line,
                <Button variant="secondary" size="sm" data-cut-action="review-open-transcript" onClick={() => openSurface('transcript')}>Open Transcript</Button>, 'lane')}
            >
              <div className="qc__fix">
                <Button variant="secondary" size="sm" data-cut-action="qc-reflow" tooltip="Split long captions and extend cues that pass too quickly" onClick={() => void reflow()}>Reflow</Button>
                <span className="qc__shift">
                  <NumberField
                    size="sm"
                    step={50}
                    unit="ms"
                    label="Shift"
                    aria-label="Caption shift in milliseconds"
                    data-cut-qc-shift=""
                    value={shiftInvalid && shiftText.trim() === '' ? null : Number(shiftText)}
                    invalid={shiftInvalid}
                    errorText={shiftInvalid ? SHIFT_ERROR : undefined}
                    onDraftChange={setShiftText}
                    onCommit={(v) => setShiftText(String(v))}
                  />
                  <Button variant="secondary" size="sm" data-cut-action="qc-shift" tooltip="Move every caption by this sync offset" onClick={() => void shift()}>Apply</Button>
                </span>
              </div>
            </AvailabilityGroup>
          </>
        )}
      </QcCard>

      {/* DELIVERY: verbal pacing (words per minute + fillers) */}
      <QcCard title="Delivery" tag="Speech pace" verb="verify.delivery" pass={delivery?.pass} data="delivery">
        {delivery === null ? (deliveryNote ? <div className="qc__err" data-cut-qc-no-transcript>{deliveryNote}</div> : <Err />) : delivery === undefined ? <Dim /> : (
          <ul className="qc__metrics">
            <li>{num(delivery.wpm)} WPM (articulation {num(delivery.articulation_wpm)}) · {num(delivery.word_count)} words</li>
            <li>{num(delivery.filler_count)} fillers · {num(delivery.fillers_per_min)}/min{delivery.note ? ` · ${delivery.note}` : ''}</li>
          </ul>
        )}
      </QcCard>

      {/* BRAND: durable project constraints, shared with publish packages. */}
      <QcCard title="Brand" tag="Brand rules" verb="verify.brand" pass={brand?.pass} data="brand">
        <div className="qc__fix">
          <span className="qc__brand-status" data-cut-qc-brand-status={project?.brand ? 'saved' : 'not-saved'}>
            {project?.brand ? 'Saved for this project' : 'Not saved'}
          </span>
          <Button variant="secondary" size="sm" data-cut-action="qc-brand" availability={brandCheck} reasonPlace="inline" onNext={editBrandKit} icon={<Icon name="check" size={14} />} tooltip="Check caption styles and output geometry against the saved brand kit" onClick={() => void runBrand()}>
            Check
          </Button>
        </div>
        <details className="qc__brand-editor" data-cut-qc-brand-editor open={brandOpen} onToggle={(e) => setBrandOpen((e.target as HTMLDetailsElement).open)}>
          <summary data-cut-qc-brand-editor-toggle>Edit brand kit</summary>
          <div className="qc__brand-grid">
            <TextField className="qc__brand-wide" label="Fonts" value={brandForm.fonts} data-cut-qc-brand-fonts="" onChange={(event) => updateBrand('fonts', event.target.value)} placeholder="Inter, Arial" />
            <TextField
              className="qc__brand-wide" label="Palette" value={brandForm.colors} data-cut-qc-brand-colors="" placeholder="#ffffff, #101820"
              invalid={paletteInvalid} errorText={paletteInvalid ? PALETTE_ERROR : undefined}
              onChange={(event) => updateBrand('colors', event.target.value)}
            />
            {splitList(brandForm.colors)?.some((color) => /^#[0-9a-f]{3,8}$/i.test(color)) && (
              <div className="qc__brand-swatches" aria-label="Brand palette preview">
                {splitList(brandForm.colors)?.filter((color) => /^#[0-9a-f]{3,8}$/i.test(color)).map((color) => (
                  // ds-allow: color the swatch shows the person's own palette entry (data, not a style value)
                  <Hint key={color} tip={color} style={{ backgroundColor: color }} />
                ))}
              </div>
            )}
            <Select
              size="sm" label="Position" data-cut-qc-brand-position="" data-cut-value={brandForm.position} value={brandForm.position}
              options={[{ value: '', label: 'Any' }, { value: 'bottom', label: 'Bottom' }, { value: 'top', label: 'Top' }, { value: 'center', label: 'Center' }]}
              onChange={(value) => updateBrand('position', value as BrandDraft['position'])}
            />
            <Select
              size="sm" label="Aspect" data-cut-qc-brand-aspect="" data-cut-value={brandForm.aspect} value={brandForm.aspect}
              options={[...(BRAND_ASPECTS.includes(brandForm.aspect as (typeof BRAND_ASPECTS)[number]) ? [] : [{ value: brandForm.aspect, label: brandForm.aspect }]), ...BRAND_ASPECTS.map((aspect) => ({ value: aspect, label: aspect }))]}
              onChange={(value) => updateBrand('aspect', value)}
            />
            <NumberField
              size="sm" label="Min size" min={1} max={512} outOfRange="reject" placeholder="24" data-cut-qc-brand-min-size=""
              value={brandForm.minSize.trim() === '' || !Number.isFinite(Number(brandForm.minSize)) ? null : Number(brandForm.minSize)}
              invalid={sizesInvalid} errorText={sizesInvalid ? SIZE_ERROR : undefined}
              onDraftChange={(text) => updateBrand('minSize', text)} onCommit={(v) => updateBrand('minSize', String(v))}
            />
            <NumberField
              size="sm" label="Max size" min={1} max={512} outOfRange="reject" placeholder="72" data-cut-qc-brand-max-size=""
              value={brandForm.maxSize.trim() === '' || !Number.isFinite(Number(brandForm.maxSize)) ? null : Number(brandForm.maxSize)}
              invalid={sizesInvalid} onDraftChange={(text) => updateBrand('maxSize', text)} onCommit={(v) => updateBrand('maxSize', String(v))}
            />
          </div>
          <div className="qc__brand-actions">
            <Button variant="primary" size="sm" data-cut-action="qc-brand-save" busy={brandBusy} icon={<Icon name="save" size={14} />} tooltip="Save these constraints in the project" onClick={() => void saveBrand()}>
              {brandBusy ? 'Saving' : 'Save'}
            </Button>
            <Button variant="quiet" size="sm" data-cut-action="qc-brand-clear" availability={brandClear} reasonPlace="inline" onNext={editBrandKit} icon={<Icon name="trash" size={14} />} tooltip="Remove the saved brand kit" onClick={() => void clearBrand()}>
              Clear
            </Button>
          </div>
        </details>
        {brandError && <div className="qc__err" data-cut-qc-brand-error>{brandError}</div>}
        {brand === null ? <Err /> : brand === undefined ? null : (
          <ul className="qc__metrics">
            <li>{brand.styles_checked} styles · {brand.source} kit{brand.note ? ` · ${brand.note}` : ''}</li>
          </ul>
        )}
      </QcCard>
    </div>
  )
}

function QcCard({ title, tag, verb, pass, data, verdict, extra, children }: {
  title: string; tag: string; verb?: string; pass?: boolean; data: string
  /** Replaces the PASS/FAIL badge (the visual review has its own verdict words). */
  verdict?: React.ReactNode
  /** Extra data-cut-* attributes of the card (the visual review's state hook). */
  extra?: Record<`data-${string}`, string | undefined>
  children: React.ReactNode
}) {
  const mark = verdict ?? (pass === undefined ? null : (
    <Badge status={pass ? 'success' : 'error'} data-cut-qc-verdict={pass ? 'pass' : 'fail'}>{pass ? 'PASS' : 'FAIL'}</Badge>
  ))
  return (
    <div
      className={`qc__card ${pass === undefined ? '' : pass ? 'qc__card--pass' : 'qc__card--fail'}`}
      data-cut-qc-card={data}
      data-cut-qc-verb={verb}
      {...extra}
    >
      <div className="qc__card-head">
        <span className="qc__card-title">{title}</span>
        {mark}
        <span className="qc__card-tag">{tag}</span>
      </div>
      {children}
    </div>
  )
}

const Dim = () => <div className="qc__dim">Not checked yet.</div>
const Err = () => <div className="qc__err">This check could not run. Choose Run quality checks to try again.</div>

/** The visual review card (verify.judge). Honest states only: completed -> the
 *  real verdict; not run -> the reason, never pass-like; failed -> the reason.
 *  `data-cut-judge` keys off the live status for the debug API. */
function JudgeCard({ judge, busy }: { judge: Cell<JudgeJobResult>; busy: boolean }) {
  // Polling (or a fresh run just cleared the prior verdict).
  if (busy && (judge === undefined || judge === null)) {
    return (
      <QcCard title="Visual review" tag="Latest render" data="judge" extra={{ 'data-cut-judge': 'running' }}>
        <div className="qc__dim">Reviewing the latest render. This can take about a minute.</div>
      </QcCard>
    )
  }
  // null = ok envelope but no usable result (defensive; never pass-like).
  if (judge === null) {
    return (
      <QcCard title="Visual review" tag="Latest render" pass={false} data="judge" extra={{ 'data-cut-judge': 'error' }} verdict={<Badge status="error">FAILED</Badge>}>
        <div className="qc__err">The review came back without a result.</div>
      </QcCard>
    )
  }
  if (judge === undefined) return null

  const { status, verdict, confidence, issues } = judge
  const reason = judge.reason ?? judge.not_run_reason
  const vKind = verdict === 'pass' ? 'pass' : verdict === 'fail' ? 'fail' : 'review'
  // Border only on a measured verdict; needs_review stays neutral (the badge carries it).
  const measured = status === 'completed' && (verdict === 'pass' || verdict === 'fail') ? verdict === 'pass' : undefined
  const hook = status === 'completed' ? (verdict ?? 'completed') : (status ?? 'unknown')

  return (
    <QcCard
      title="Visual review" tag="Latest render" pass={measured} data="judge" extra={{ 'data-cut-judge': hook }}
      verdict={status === 'completed' && verdict ? (
        <span className={`rr-judge__badge rr-judge__badge--${vKind}`} data-cut-qc-verdict={verdict}>
          {verdict === 'needs_review' ? 'NEEDS REVIEW' : verdict.toUpperCase()}
        </span>
      ) : undefined}
    >
      {status === 'completed' ? (
        <ul className="qc__metrics">
          <li>
            {typeof confidence === 'number' ? `${confidence.toFixed(2)} confidence` : 'Confidence not given'}
            {' · '}
            {typeof issues === 'number' ? `${issues} issue${issues === 1 ? '' : 's'}` : 'Issues not counted'}
          </li>
          {typeof issues === 'number' && issues > 0 && (
            <li>Open the Render history & checks tab for each issue and a link to its time.</li>
          )}
        </ul>
      ) : status === 'not_run' ? (
        <div className="qc__dim" data-cut-judge-reason>
          The review did not run{reason ? `: ${reason}` : '.'}
          <JudgeSetupStep reason={reason} />
        </div>
      ) : (
        <div className="qc__err" data-cut-judge-reason>
          The review failed{reason ? `: ${reason}` : '.'}
          <JudgeSetupStep reason={reason} />
        </div>
      )}
    </QcCard>
  )
}

/** P7: when the review could not run, the step is where the person tried it (Settings > Services & integrations). */
function JudgeSetupStep({ reason }: { reason: string | undefined }) {
  if (!reason) return null
  return (
    <div className="qc__judge-step">
      <Button variant="secondary" size="sm" data-cut-action="review-open-services" onClick={() => openSurface('settings-services-integrations')}>Open Services & integrations</Button>
    </div>
  )
}
