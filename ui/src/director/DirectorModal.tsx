// director/DirectorModal — the agent-native DIRECTOR surface for subject-aware
// reframe. Role: drive the foundation-model
// director loop from the UI — render.direct builds a per-scene CONTACT SHEET, the
// user (or the driving agent) picks WHICH subject each shot follows, render.reframe
// executes with that brief, and render.qc reviews the output. This is the human
// face of the same verbs an agent drives headless; the CV does the dense tracking,
// the director decides the editorial "which subject" call the whale editors lack.
// Callers: topbar (Format → "Direct…"). Deps: lib/client (verbs + director types).

import { engineMediaUrl } from '../lib/mediaUrl'
import { MediaImage } from '../lib/MediaImage'
import { useCallback, useEffect, useRef, useState } from 'react'
import {
  callVerb,
  type DirectorResult,
  type QcResult,
  type VerbResults,
} from '../lib/client'
import { Icon } from '../icons'
import { Button } from '../ds/controls'
import { Segmented } from '../ds/controls'
import { Notice, Progress } from '../ds/feedback'
import { Dialog } from '../ds/overlays'
import './director.css'

export interface DirectorModalProps {
  /** Target aspect (e.g. "9:16") — the reframe geometry. */
  aspect: string
  /** Subject class preset (talking_head/sports/pets/cars/general). */
  preset: 'talking_head' | 'sports' | 'pets' | 'cars' | 'general'
  onClose: () => void
}

/** The kind of subject the person chose, in words (the code stays in the verb's arguments). */
const PRESET_WORDS: Record<DirectorModalProps['preset'], string> = {
  talking_head: 'Talking head',
  sports: 'Sports',
  pets: 'Pets',
  cars: 'Cars',
  general: 'General',
}

/** What went wrong at each step, for a person; what the engine said goes under "Details". */
const FAILURE_WORDS = {
  directing: 'The scenes could not be analyzed. Close this window and try again.',
  rendering: 'The reframe could not be finished. Try again.',
  reviewing: 'The quality check could not be finished. Try again.',
} as const
type FailedStep = keyof typeof FAILURE_WORDS

type Phase = 'directing' | 'pick' | 'rendering' | 'done' | 'reviewing' | 'error'
/** Per-scene pick: auto = CV ranker (omit from direction); widen; or a candidate cx. */
type Pick = { kind: 'auto' } | { kind: 'widen' } | { kind: 'cx'; cx: number; label: string }

/** Poll a job to completion; returns the job's `result` payload. */
async function pollJob(
  jobId: string,
  onProgress?: (p: number) => void,
): Promise<unknown> {
  for (;;) {
    const r = await callVerb('jobs.status', { job_id: jobId })
    const res = r.result as VerbResults['jobs.status'] | undefined
    if (onProgress && typeof res?.progress === 'number') onProgress(res.progress)
    if (res?.state === 'done') return (res as { result?: unknown }).result
    if (res?.state === 'failed') {
      throw new Error(res.error?.message ?? res.error?.code ?? 'job failed')
    }
    await new Promise((resolve) => setTimeout(resolve, 700))
  }
}

export default function DirectorModal({ aspect, preset, onClose }: DirectorModalProps) {
  const [phase, setPhase] = useState<Phase>('directing')
  const [err, setErr] = useState<string | null>(null)
  const [failedStep, setFailedStep] = useState<FailedStep>('directing')
  const [director, setDirector] = useState<DirectorResult | null>(null)
  const [picks, setPicks] = useState<Record<number, Pick>>({})
  const [reframeId, setReframeId] = useState<string | null>(null)
  const [qc, setQc] = useState<QcResult | null>(null)
  const [progress, setProgress] = useState(0)
  const cancelled = useRef(false)

  // Step 1 — render.direct → the contact sheet. Runs once on open.
  useEffect(() => {
    cancelled.current = false
    void (async () => {
      try {
        const r = await callVerb('render.direct', { preset })
        const jobId = (r.result as { job_id?: string } | undefined)?.job_id
        if (!jobId) throw new Error(r.error?.message ?? r.error?.code ?? 'render.direct rejected')
        const out = (await pollJob(jobId, (p) => !cancelled.current && setProgress(p))) as DirectorResult
        if (cancelled.current) return
        setDirector(out)
        const init: Record<number, Pick> = {}
        out.scenes?.forEach((s) => { init[s.scene] = { kind: 'auto' } })
        setPicks(init)
        setPhase('pick')
      } catch (e) {
        if (!cancelled.current) { setErr(e instanceof Error ? e.message : String(e)); setFailedStep('directing'); setPhase('error') }
      }
    })()
    return () => { cancelled.current = true }
  }, [preset])

  const setPick = useCallback((scene: number, pick: Pick) => {
    setPicks((prev) => ({ ...prev, [scene]: pick }))
  }, [])

  // Step 2 — render.reframe with the director brief built from non-auto picks.
  const render = useCallback(async () => {
    if (!director) return
    setPhase('rendering'); setProgress(0); setErr(null)
    const direction: Record<string, { cx?: number; mode?: 'widen' }> = {}
    for (const [scene, pick] of Object.entries(picks)) {
      if (pick.kind === 'cx') direction[scene] = { cx: pick.cx }
      else if (pick.kind === 'widen') direction[scene] = { mode: 'widen' }
      // 'auto' → omit → the CV ranker decides that scene.
    }
    try {
      const r = await callVerb('render.reframe', {
        aspect,
        preset,
        ...(Object.keys(direction).length ? { direction } : {}),
        rationale: 'director (UI)',
      })
      const result = r.result as { job_id?: string; reframe_id?: string } | undefined
      if (!result?.job_id) throw new Error(r.error?.message ?? r.error?.code ?? 'reframe rejected')
      await pollJob(result.job_id, (p) => setProgress(p))
      setReframeId(result.reframe_id ?? null)
      setQc(null)
      setPhase('done')
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e)); setFailedStep('rendering'); setPhase('error')
    }
  }, [director, picks, aspect, preset])

  // Step 3 — render.qc reviews the reframed output.
  const review = useCallback(async () => {
    if (!reframeId) return
    setPhase('reviewing'); setProgress(0); setErr(null)
    try {
      const r = await callVerb('render.qc', { reframe_id: reframeId, preset })
      const jobId = (r.result as { job_id?: string } | undefined)?.job_id
      if (!jobId) throw new Error(r.error?.message ?? r.error?.code ?? 'Quality review was rejected')
      const out = (await pollJob(jobId, (p) => setProgress(p))) as QcResult
      setQc(out)
      setPhase('done')
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e)); setFailedStep('reviewing'); setPhase('error')
    }
  }, [reframeId, preset])

  const pct = Math.round(progress * 100)

  const busyWords = phase === 'directing' ? 'Analyzing scenes…' : phase === 'rendering' ? 'Reframing…' : 'Reviewing the result…'

  // Closable at every moment: closing does not cancel the work (this window sends no cancel); it goes on
  // and its job shows in the status bar. The dialog is therefore not `busy` (a busy dialog cannot close).
  return (
    <Dialog
      size="md"
      title={`Smart reframe to ${aspect}`}
      description={PRESET_WORDS[preset]}
      onClose={onClose}
      closeProps={{ 'data-cut-director-close': '' }}
      data-cut-director=""
      scrimProps={{ 'data-cut-director-scrim': '' }}
    >
      {(phase === 'directing' || phase === 'rendering' || phase === 'reviewing') && (
        <div className="dir-busy" data-cut-director-busy={phase}>
          <Progress value={pct} phase={busyWords} label="Smart reframe" />
        </div>
      )}

      {phase === 'error' && (
        <div className="dir-error" data-cut-director-error>
          <Notice tone="error" live="off">
            {FAILURE_WORDS[failedStep]}
            {err ? <span className="dir-error-details" data-cut-director-error-details> <strong>Details:</strong> {err}</span> : null}
          </Notice>
          <Button data-cut-director-error-close onClick={onClose}>Close</Button>
        </div>
      )}

      {phase === 'pick' && director && (
        <div className="dir-pick" data-cut-director-pick>
          {director.contact_sheet_url && (
            <MediaImage className="dir-sheet" data-cut-director-sheet src={engineMediaUrl(director.contact_sheet_url)} alt="Contact sheet of every scene" />
          )}
          <div className="dir-hint">Choose who each shot follows. <b>Auto</b> lets Cut decide by who is speaking or most prominent.</div>
          <div className="dir-scenes">
            {director.scenes.map((s) => {
              const cur = picks[s.scene] ?? { kind: 'auto' as const }
              const value = cur.kind === 'cx' ? cur.label : cur.kind
              return (
                <div className="dir-scene" key={s.scene} data-cut-director-scene={s.scene}>
                  <span className="dir-scene-n">Scene {s.scene}</span>
                  <Segmented
                    className="dir-opts"
                    label={`Who scene ${s.scene} follows`}
                    mode="toggle"
                    variant="wrap"
                    size="sm"
                    value={value}
                    onChange={(next) => {
                      if (next === 'auto') setPick(s.scene, { kind: 'auto' })
                      else if (next === 'widen') setPick(s.scene, { kind: 'widen' })
                      else {
                        const c = s.candidates.find((candidate) => candidate.label === next)
                        if (c) setPick(s.scene, { kind: 'cx', cx: c.cx, label: c.label })
                      }
                    }}
                    options={[
                      { value: 'auto', label: 'Auto', props: { 'data-cut-pick': 'auto' } },
                      ...s.candidates.map((c) => ({
                        value: c.label,
                        label: c.label,
                        icon: c.has_face ? <Icon name="matte" size={14} tone="brand" label="Face found" /> : undefined,
                        tooltip: `${c.cls}${c.has_face ? ' · face' : ''}`,
                        props: { 'data-cut-pick': c.label },
                      })),
                      { value: 'widen', label: 'Widen', props: { 'data-cut-pick': 'widen' } },
                    ]}
                  />
                </div>
              )
            })}
          </div>
          <div className="dir-actions">
            <Button variant="primary" data-cut-director-render onClick={() => void render()}>
              Reframe to {aspect}
            </Button>
          </div>
        </div>
      )}

      {phase === 'done' && (
        <div className="dir-done" data-cut-director-done>
          <div className="dir-done-msg"><Icon name="check" size={16} tone="success" /> Reframed to {aspect}.</div>
          {qc && (
            <div className="dir-qc" data-cut-director-qc>
              <div className={`dir-qc-verdict ${qc.review_count > 0 ? 'dir-qc-verdict--flag' : 'dir-qc-verdict--ok'}`}>
                Quality checks: {qc.review_count > 0 ? `${qc.review_count} of ${qc.scene_count} scenes flagged` : `all ${qc.scene_count} scenes look good`}
              </div>
              {qc.qc_sheet_url && <MediaImage className="dir-sheet" data-cut-director-qc-sheet src={engineMediaUrl(qc.qc_sheet_url)} alt="Quality check review sheet" />}
              {qc.review_count > 0 && (
                <ul className="dir-qc-list">
                  {qc.scenes.filter((s) => s.needs_review).map((s) => (
                    <li key={s.scene}>Scene {s.scene}: {s.issues.join(', ') || 'review'}</li>
                  ))}
                </ul>
              )}
            </div>
          )}
          <div className="dir-actions">
            {!qc && <Button data-cut-director-review onClick={() => void review()}>Review quality checks</Button>}
            {qc && qc.review_count > 0 && (
              <Button data-cut-director-repick onClick={() => setPhase('pick')}>Re-pick and fix</Button>
            )}
            <Button variant="primary" data-cut-director-done-close onClick={onClose}>Done</Button>
          </div>
        </div>
      )}
    </Dialog>
  )
}
