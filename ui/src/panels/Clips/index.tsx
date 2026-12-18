// panels/Clips — the social-repurposing drawer for clip.candidates and
// render.bundle.
//
// Role: a right-side drawer (the MusicBed/Grade drawer family) that turns ONE
// edit into shareable short-form. On open it calls clip.candidates and shows
// the ranked windows as cards (thumbnail + excerpt + score + the honest "why");
// one click on a card fires render.bundle for that window across the selected
// platforms, polls the job, and lists the per-platform downloadable files.
//
// RECEIPT PHILOSOPHY: the user sees a CLEAN result — a tidy list of
// "9:16 ✓ · 1:1 ✓" files with open links. The per-platform receipt verdict is a
// single pass/fail badge; the full receipt stays in the Inspect rail (not dumped
// here). Honest labeling: the candidate ranking says scoring:"heuristic".
//
// Callers: App.tsx (mounted when activeDrawer === 'clips'). Deps: lib/client,
// the shared Drawer (ds/overlays), ./clips.css.

import { noTranscriptKind, type NoTranscriptKind } from '../../lib/noTranscript'
import { useCallback, useEffect, useRef, useState } from 'react'
import {
  callVerb,
  exportUrl,
  type ClipCandidate,
  type ClipCandidatesResult,
  type BundleResult,
  type BundlePlatform,
  type Project,
} from '../../lib/client'
import { Icon } from '../../icons'
import ClipThumb from './ClipThumb'
import { Button, Chip } from '../../ds/controls'
import { Card } from '../../ds/containers'
import { Drawer } from '../../ds/overlays'
import { EmptyState, Loading, Notice } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { humanFailureMessage } from '../../lib/userActionFeedback'
import { MediaDownloadLink } from '../../lib/MediaDownloadLink'
import { timecode } from '../Timeline/layout'
import { stepFor } from '../drawers/StartState'
import '../drawers/drawers.css'
import './clips.css'
import { Hint } from '../../components/Hint'

export interface ClipsDrawerProps {
  /** The open project. Unknown (not passed) keeps the drawer usable; null means none is open. */
  project?: Project | null
  onClose: () => void
}

/** The platforms a bundle can target (default all on). */
const PLATFORMS = ['9:16', '1:1', '16:9'] as const
const PLATFORM_LABELS: Record<(typeof PLATFORMS)[number], string> = {
  '9:16': 'Vertical',
  '1:1': 'Square',
  '16:9': 'Widescreen',
}

function fmtDur(ms: number): string {
  const s = Math.round(ms / 1000)
  return s >= 60 ? `${Math.floor(s / 60)}m${String(s % 60).padStart(2, '0')}s` : `${s}s`
}

/** A score badge 0..1 → a 0..100 chip with a hot/warm/cool class. */
function scoreClass(score: number): string {
  if (score >= 0.6) return 'clip-score--hot'
  if (score >= 0.4) return 'clip-score--warm'
  return 'clip-score--cool'
}

export default function ClipsDrawer({ project, onClose }: ClipsDrawerProps) {
  const [loading, setLoading] = useState(true)
  const [result, setResult] = useState<ClipCandidatesResult | null>(null)
  const [err, setErr] = useState<string | null>(null)
  // Per-candidate bundle state, keyed by candidate at_ms (stable within a run).
  const [bundling, setBundling] = useState<number | null>(null)
  const [bundleOf, setBundleOf] = useState<Record<number, BundleResult>>({})
  const [platforms, setPlatforms] = useState<Set<string>>(new Set(PLATFORMS))
  const pollTimer = useRef<number | null>(null)
  const [noTranscript, setNoTranscript] = useState<NoTranscriptKind | null>(null)

  // Esc closes (drawer family convention).
  // Clear the bundle poll ONLY on unmount (not tied to onClose, whose ref
  // changes every App render — folding it above killed the poll on re-render).
  useEffect(() => () => { if (pollTimer.current) window.clearTimeout(pollTimer.current) }, [])

  // Load candidates on open.
  const load = useCallback(async () => {
    setLoading(true)
    setErr(null)
    const r = await callVerb('clip.candidates', { count: 6 })
    const missing = noTranscriptKind(r.error)
    if (r.ok && r.result) setResult(r.result)
    else if (missing) { setResult(null); setNoTranscript(missing) }
    else setErr(humanFailureMessage(r.error, 'The best moments could not be found. Try again.'))
    if (!missing) setNoTranscript(null)
    setLoading(false)
  }, [])
  useEffect(() => {
    void load()
  }, [load])

  const togglePlatform = (p: string) => {
    if (platforms.has(p) && platforms.size === 1) {
      return
    }
    setErr(null)
    setPlatforms((prev) => {
      const next = new Set(prev)
      if (next.has(p)) next.delete(p)
      else next.add(p)
      return next
    })
  }

  // Fire render.bundle for a candidate, then poll the job to completion.
  const makeBundle = useCallback(
    async (c: ClipCandidate) => {
      if (bundling !== null) return
      const sel = PLATFORMS.filter((p) => platforms.has(p))
      if (sel.length === 0) return
      setBundling(c.at_ms)
      setErr(null)
      const r = await callVerb('render.bundle', {
        candidate: { at_ms: c.at_ms, dur_ms: c.dur_ms },
        platforms: sel,
        rationale: 'user: social bundle from Clips',
      })
      if (!r.ok || !r.result) {
        setErr(humanFailureMessage(r.error, 'The bundle could not be made. Try again.'))
        setBundling(null)
        return
      }
      const jobId = (r.result as { job_id: string }).job_id
      // Poll jobs.status until done/failed.
      const poll = async () => {
        const j = await callVerb('jobs.status', { job_id: jobId })
        if (j.ok && j.result) {
          const st = j.result.state
          if (st === 'done') {
            const out = j.result.result as BundleResult | undefined
            if (out) setBundleOf((prev) => ({ ...prev, [c.at_ms]: out }))
            setBundling(null)
            return
          }
          if (st === 'failed') {
            setErr(humanFailureMessage(j.result.error, 'The bundle could not be made. Try again.'))
            setBundling(null)
            return
          }
        }
        pollTimer.current = window.setTimeout(() => void poll(), 1000)
      }
      pollTimer.current = window.setTimeout(() => void poll(), 800)
    },
    [bundling, platforms],
  )

  const candidates = result?.candidates ?? []
  const selectedPlatforms = PLATFORMS.filter((p) => platforms.has(p))
  const startConditions = {
    'project.none': project === null,
    'captions.not-installed': noTranscript === 'captions_missing',
    'transcript.none': noTranscript === 'not_transcribed',
  }
  const nothing = !loading && candidates.length === 0

  return (
    <Drawer
      size="lg"
      title="Repurpose into shorts"
      description="Pick a strong moment, choose the shapes you need, and create a validated set of shareable videos."
      onClose={onClose}
      closeProps={{ 'data-cut-clips-close': '' }}
      scrimProps={{ 'data-cut-clips-scrim': '' }}
      data-cut-clips
      data-cut-clips-open="true"
    >
      <div className="dr-body">
        {loading && <Loading label="Finding the best moments" data-cut-clips-loading />}

        <AvailabilityGroup
          id="clips-start" conditions={startConditions} blocked="replace"
          renderEmpty={(answer, line) => {
            const step = stepFor(answer)
            return (
              <div data-cut-clips-empty>
                <EmptyState
                  form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
                  action={step ? <Button variant="cut" data-cut-action="clips-start-step" onClick={step.run}>{step.label}</Button> : undefined}
                />
              </div>
            )
          }}
        >
        {err && !loading ? (
          <EmptyState
            form="rail" variant="error" text={err} data-cut-clips-error
            action={<Button variant="secondary" data-cut-action="clips-retry" onClick={() => void load()}>Try again</Button>}
          />
        ) : nothing ? (
          <div data-cut-clips-empty>
            <EmptyState form="rail" variant="no-content" text="No strong moments found in this video." detail={result?.note} />
          </div>
        ) : (
          <>
            {err && <Notice tone="error" live="assertive" data-cut-clips-error onDismiss={() => setErr(null)} dismissLabel="Dismiss" dismissProps={{ 'data-cut-clips-error-dismiss': '' }}>{err}</Notice>}
            <div className="clips-platforms" data-cut-clips-platforms>
              <span className="dr-field__label">Output formats</span>
              {PLATFORMS.map((p) => (
                <FormatChip key={p} format={p} on={platforms.has(p)} last={platforms.has(p) && platforms.size === 1} onToggle={() => togglePlatform(p)} />
              ))}
            </div>
            {candidates.length > 0 && (
              <p className="dr-note">Suggestions use opening strength and pacing as guides. Review each reason and choose what fits.</p>
            )}
            <div className="clips-list" data-cut-clips-list>
              {candidates.map((c) => (
                <CandidateCard
                  key={c.at_ms} c={c} done={bundleOf[c.at_ms]} isBundling={bundling === c.at_ms} anyBundling={bundling !== null}
                  label={`Make bundle → ${selectedPlatforms.join(' · ')}`} onMake={() => void makeBundle(c)} onError={setErr}
                />
              ))}
            </div>
          </>
        )}
        </AvailabilityGroup>
      </div>
    </Drawer>
  )
}

function FormatChip({ format, on, last, onToggle }: { format: (typeof PLATFORMS)[number]; on: boolean; last: boolean; onToggle: () => void }) {
  const answer = useControl('clips-platform', { 'drawers.last-format': last })
  return (
    <Chip
      variant="filter"
      pressed={on}
      availability={answer}
      data-cut-clips-platform={format}
      data-cut-action="clips-platform"
      data-cut-on={on}
      aria-label={`${PLATFORM_LABELS[format]} video, ${format}`}
      onClick={onToggle}
    >
      {format} {PLATFORM_LABELS[format]}
    </Chip>
  )
}

function CandidateCard({ c, done, isBundling, anyBundling, label, onMake, onError }: {
  c: ClipCandidate
  done: BundleResult | undefined
  isBundling: boolean
  anyBundling: boolean
  label: string
  onMake: () => void
  onError: (message: string) => void
}) {
  const answer = useControl('clip-make', { 'operation.running': anyBundling && !isBundling })
  return (
    <Card
      variant="standard"
      className="clip-card"
      data-cut-clip-card={c.at_ms}
      title={
        <span className="clip-row1">
          <span className={`clip-score ${scoreClass(c.score)}`} data-cut-clip-score>{Math.round(c.score * 100)}</span>
          <span className="clip-dur" data-cut-clip-dur>{fmtDur(c.dur_ms)}</span>
          <span className="clip-subscores">hook {Math.round(c.hook_score * 100)} · retention {Math.round(c.retention_score * 100)}</span>
        </span>
      }
    >
      <div className="clip-body">
        <ClipThumb atMs={c.at_ms} />
        <div className="clip-meta">
          <span className="clip-dur" data-cut-clip-range>Source {timecode(c.at_ms)} to {timecode(c.at_ms + c.dur_ms)}</span>
          <p className="clip-excerpt" data-cut-clip-excerpt>{c.transcript_excerpt}</p>
          <p className="clip-why" data-cut-clip-why>{c.reason}</p>
          {!done ? (
            <Button className="clip-make" data-cut-clip-make={c.at_ms} data-cut-action="clip-make" availability={answer} busy={isBundling} onClick={onMake}>
              {isBundling ? 'Rendering pack…' : label}
            </Button>
          ) : (
            <BundleResultView result={done} onError={onError} />
          )}
        </div>
      </div>
    </Card>
  )
}

/** Map a bundle file path to its download URL through the shared mapper.
 *  Bundle packs are written into the project's exports/ subtree
 *  (fence_project_output_path), so this stays the project-relative
 *  /api/export/<rel> shape; a path outside the project would get the
 *  exact-file shape instead. Either way the server fences the request. */
function bundleFileUrl(path: string | null | undefined): string | null {
  return path ? exportUrl(path) : null
}

/** The clean per-bundle result: one row per platform with a pass badge + the
 *  files. The full receipt lives in the Inspect rail, not here. */
function BundleResultView({ result, onError }: { result: BundleResult; onError: (message: string) => void }) {
  const status = result.status ?? (result.platforms.every((platform) => platform.pass === true) ? 'ready' : 'needs_review')
  const statusLabel = status === 'ready' ? 'Package ready' : status === 'blocked' ? 'Package blocked' : 'Package needs review'
  return (
    <div className="clip-bundle" data-cut-clip-bundle={result.bundle_id} data-cut-package-status={status} role="status" aria-live="polite">
      <div className={`clip-bundle-head clip-bundle-head--${status}`}>
        <Icon name={status === 'ready' ? 'check' : 'warning'} size={14} tone={status === 'ready' ? 'success' : 'warn'} />
        {statusLabel} · {result.platforms.length} {result.platforms.length === 1 ? 'format' : 'formats'}
      </div>
      {result.platforms.map((p: BundlePlatform) => (
        <div className="clip-bundle-row" data-cut-bundle-platform={p.aspect} key={p.aspect}>
          <span className="clip-bundle-aspect">{p.aspect}</span>
          <Hint
            className={`clip-bundle-pass ${p.pass ? 'clip-bundle-pass--ok' : 'clip-bundle-pass--fail'}`}
            data-cut-bundle-pass={String(p.pass)}
            tip={p.receipt_id ? `receipt ${p.receipt_id} — open Inspect for detail` : 'unverified'}
          >
            {p.pass === null ? 'unverified' : p.pass ? <Icon name="check" size={14} tone="success" label="passed" /> : <Icon name="warning" size={14} tone="warn" label="check failed" />}
          </Hint>
          <span className="clip-bundle-files">
            {bundleFileUrl(p.path) && (
              <MediaDownloadLink resource={bundleFileUrl(p.path)!} onFailure={onError} target="_blank" rel="noreferrer" data-cut-bundle-file="mp4">mp4</MediaDownloadLink>
            )}
            {p.caption_count > 0 && bundleFileUrl(p.caption_path) && (
              <MediaDownloadLink resource={bundleFileUrl(p.caption_path)!} onFailure={onError} target="_blank" rel="noreferrer" data-cut-bundle-file="srt">srt</MediaDownloadLink>
            )}
            {p.caption_count > 0 && bundleFileUrl(p.vtt_path) && (
              <MediaDownloadLink resource={bundleFileUrl(p.vtt_path)!} onFailure={onError} target="_blank" rel="noreferrer" data-cut-bundle-file="vtt">vtt</MediaDownloadLink>
            )}
          </span>
        </div>
      ))}
      <div className="clip-bundle-manifest">
        {bundleFileUrl(result.manifest_path) ? (
          <MediaDownloadLink resource={bundleFileUrl(result.manifest_path)!} onFailure={onError} target="_blank" rel="noreferrer" data-cut-bundle-manifest>
            manifest.json
          </MediaDownloadLink>
        ) : <span>manifest unavailable</span>}
        {result.manifest_hash && <Hint tip={result.manifest_hash}>hashed manifest</Hint>}
      </div>
      {result.issues?.length > 0 && (
        <ul className="clip-bundle-issues" data-cut-bundle-issues>
          {result.issues.map((issue, index) => (
            <li key={`${issue.code}-${issue.aspect ?? 'package'}-${index}`} data-cut-bundle-issue={issue.severity}>
              {issue.aspect ? `${issue.aspect}: ` : ''}{issue.detail}
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}
