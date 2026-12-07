// panels/Review/Receipts.tsx — the Render history & checks tab: RenderReceipt cards
// Verdict banner readable across the room (`6/6 PASS` /
// `2 FAILED` / amber `CHECKING…`); check rows with status dot + key metric;
// click row → expandable evidence block with measured values and CLICKABLE
// timecode seek links (evidence is data, never prose-only).
// Profile-aware battery: checks waived by a footage profile render WAIVED
// (amber-muted — never green; measured outcome shown), and the
// `footage_profile` entry renders as a metadata row, not a check row.
// Judge (verify.judge): completed → verdict badge (pass=green / fail=red /
// needs_review=amber) + confidence + backend/cost line + issues with seek
// links; not_run → dashed-amber stub (a stub never looks like a pass, rule 3);
// error → red line with the cause.
// Callers: Review/index.tsx. Deps: ./shared, lib/client types.

import { useId, useState } from 'react'
import { editorMedia } from '../../lib/editorMedia'
import { exportUrl as sharedExportUrl } from '../../lib/client'
import type { CheckResult, JudgeEnvelope, JudgeIssue, RenderReceipt } from '../../lib/client'
import { Icon } from '../../icons'
import { TemporalPoint } from '../../components/TemporalNavigation'
import { dispatchVerb, fmtDur, fmtTc } from './shared'
import { ExportCheckReceiptList, summarizeExportChecks } from '../../components/exportChecks'
import { createExportCheckActionHandler, withoutCommands } from '../../components/exportChecks/actions'
import ReceiptRerunControl from './ReceiptRerunControl'
import { encodeLine } from './encodeLine'
import { isNotApplicable, notApplicable } from '../../lib/checkApplicability'
import { unmeasuredReason } from '../../statusbar/receiptSummary'
import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { EmptyState } from '../../ds/feedback'
import { checkLabel, senseLabel } from './reviewText'
import { Hint } from '../../components/Hint'
import { outputDirectoryForPath } from '../../lib/exportDestination'
import { isTauri, revealExportFolder } from '../../lib/tauri'
import { writeClipboardText } from '../../lib/clipboard'

/** Map a render's output path to its download URL. Delegates to the shared
 *  cross-platform mapper (lib/clientUrls), like panels/Clips.
 *
 *  It used to own a private copy that returned null unless the path sat under
 *  an `/exports/` segment — so a render delivered to the user's chosen export
 *  folder had NO download link at all, and the copy also missed Windows
 *  backslash paths. The shared mapper emits the exact-file URL for those, which
 *  the engine now serves (fenced to the authorized export roots). */
function exportUrl(absPath: string | null | undefined): string | null {
  return absPath ? sharedExportUrl(absPath) : null
}

export interface ReceiptsProps {
  receipts: RenderReceipt[]
  onSeek: (atMs: number) => void
}

export default function Receipts({ receipts, onSeek }: ReceiptsProps) {
  if (receipts.length === 0) {
    // D30: no render yet. Sentence only (no Export route exists yet).
    return <EmptyState form="rail" variant="no-content" text="No renders yet. Choose Export in the top bar to make one." data-cut-receipts-empty="" />
  }
  // Newest first — prop order is oldest-first (receipt_ready appends).
  const newestFirst = [...receipts].reverse()
  return (
    <div className="rr-receipts" data-cut-receipts="">
      {newestFirst.map((r) => (
        <ReceiptCard key={r.render_id} receipt={r} onSeek={onSeek} />
      ))}
    </div>
  )
}

// ---------------------------------------------------------------------------
// Verdict math: a check with a non-boolean `pass` is PENDING (still running).
// The footage_profile entry documents (never gates) — excluded from counts.
// ---------------------------------------------------------------------------

/** Details payload a profile-waived check carries (perception waive()). */
interface WaiverDetails {
  waived_by_profile?: string
  waiver_reason?: string
  measured_pass?: boolean
}
const isObject = (v: unknown): v is object => v !== null && typeof v === 'object'
const stringProp = (v: object, name: string): string | undefined => {
  const value = Reflect.get(v, name)
  return typeof value === 'string' ? value : undefined
}
const numberProp = (v: object, name: string): number | undefined => {
  const value = Reflect.get(v, name)
  return typeof value === 'number' ? value : undefined
}

function waiverOf(c: CheckResult): WaiverDetails | null {
  const d = c.details
  if (!isObject(d) || !stringProp(d, 'waived_by_profile')) return null
  return {
    waived_by_profile: stringProp(d, 'waived_by_profile'),
    waiver_reason: stringProp(d, 'waiver_reason'),
    measured_pass: Reflect.get(d, 'measured_pass') === true ? true : Reflect.get(d, 'measured_pass') === false ? false : undefined,
  }
}

/** Terminal instrumentation gap. It gates the receipt, but is not a measured
 * content failure and must never feed the repair count. */
function isUnmeasured(c: CheckResult): boolean {
  const d = c.details
  return isObject(d)
    && (stringProp(d, 'status') === 'unmeasured' || Reflect.get(d, 'measured') === false)
}

/** Gating checks = everything except the footage_profile metadata entry. */
function gatingChecks(r: RenderReceipt): CheckResult[] {
  return (r.checks ?? []).filter((c) => c.name !== 'footage_profile')
}

function verdictOf(r: RenderReceipt): { label: string; kind: 'pass' | 'fail' | 'pending' | 'unmeasured' } {
  // Checks that do not apply to this export are counted apart, never as a pass.
  const notApplicableCount = gatingChecks(r).filter(isNotApplicable).length
  const na = notApplicableCount > 0 ? ` · ${notApplicableCount} N/A` : ''
  const checks = gatingChecks(r).filter((c) => !isNotApplicable(c))
  if (checks.length === 0 && notApplicableCount > 0) return { label: `${notApplicableCount} N/A`, kind: 'pending' }
  const pending = checks.filter((c) => typeof c.pass !== 'boolean').length
  const unmeasured = checks.filter(isUnmeasured).length
  const failed = checks.filter((c) => c.pass === false && !isUnmeasured(c)).length
  if (pending > 0 || checks.length === 0) return { label: 'CHECKING…', kind: 'pending' }
  if (failed > 0) {
    return {
      label: `${failed} FAILED${unmeasured > 0 ? ` · ${unmeasured} UNMEASURED` : ''}`,
      kind: 'fail',
    }
  }
  if (unmeasured > 0) return { label: `${unmeasured} UNMEASURED`, kind: 'unmeasured' }
  const waived = checks.filter((c) => waiverOf(c)).length
  const allWaived = waived === checks.length
  // Waivers don't break the aggregate, but the banner must not read as green PASS.
  if (allWaived) return { label: `${waived} WAIVED`, kind: 'pending' }
  if (waived > 0) return { label: `${checks.length - waived}/${checks.length} PASS · ${waived} waived`, kind: 'pending' }
  return {
    label: `${checks.length}/${checks.length} PASS${na}`,
    kind: 'pass',
  }
}

/** Pull one headline metric out of a check's details (`−14.1 LUFS` style). */
function keyMetric(c: CheckResult): string {
  const d = c.details
  if (!d || typeof d !== 'object') return ''
  const integrated = numberProp(d, 'integrated_lufs')
  if (integrated != null) return `${integrated.toFixed(1)} LUFS`
  const peak = numberProp(d, 'true_peak_db')
  if (peak != null) return `${peak.toFixed(1)} dBTP`
  const duration = numberProp(d, 'duration_ms')
  if (duration != null) return fmtDur(duration)
  const count = numberProp(d, 'count')
  if (count != null) return `×${count}`
  // generic fallback: first numeric field
  for (const [k, v] of Object.entries(d)) {
    if (typeof v === 'number') return k.endsWith('_ms') ? fmtTc(v) : String(v)
  }
  return ''
}

/** Recursively collect `*_ms` timestamps from evidence → seek chips (cap 8). */
function collectSeeks(evidence: unknown, out: Array<{ label: string; ms: number }> = []): Array<{ label: string; ms: number }> {
  if (out.length >= 8 || !evidence || typeof evidence !== 'object') return out
  for (const [k, v] of Object.entries(evidence)) {
    if (out.length >= 8) break
    if (k.endsWith('_ms') && typeof v === 'number') out.push({ label: k.replace(/_ms$/, ''), ms: v })
    else if (k.endsWith('_ms') && Array.isArray(v) && typeof v[0] === 'number') out.push({ label: k.replace(/_ms$/, ''), ms: v[0] })
    else if (typeof v === 'object') collectSeeks(v, out)
  }
  return out
}

interface CardProps {
  receipt: RenderReceipt
  onSeek: (atMs: number) => void
}

/** " · 24 Nov 02:21" from the receipt's own time; nothing when it cannot be read. */
function checksTime(ts: string | undefined): string {
  const at = ts ? new Date(ts) : null
  if (!at || Number.isNaN(at.getTime())) return ''
  return ` · ${at.toLocaleString(undefined, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })}`
}

function ReceiptCard({ receipt, onSeek }: CardProps) {
  const cardId = useId()
  const [downloadError, setDownloadError] = useState<string | null>(null)
  const [expanded, setExpanded] = useState<string | null>(null)
  const [folderNote, setFolderNote] = useState('')
  const [openingFolder, setOpeningFolder] = useState(false)
  // With the export check list the headline is the list's own summary, so the card says it once.
  const listed = receipt.export_checks ? summarizeExportChecks(receipt.export_checks, 'finished_file') : null
  const v = listed
    ? { label: listed.text, kind: (listed.mark === 'fine' ? 'pass' : listed.mark === 'not_checked' ? 'unmeasured' : 'fail') as 'pass' | 'unmeasured' | 'fail' }
    : verdictOf(receipt)
  const profileEntry = (receipt.checks ?? []).find((c) => c.name === 'footage_profile')
  const encode = encodeLine(receipt)
  const notMeasured = receipt.export_checks ? null : unmeasuredReason(gatingChecks(receipt))
  const downloadUrl = exportUrl(receipt.output_path)
  const folder = receipt.output_path ? outputDirectoryForPath(receipt.output_path) : null
  // D32: a render without a video file keeps its Download in place, greyed with its reason.
  const download = useControl('receipt-download', { 'review.no-output-file': !downloadUrl })

  return (
    <div className={`rr-rc rr-rc--${v.kind}`} data-cut-receipt={receipt.render_id}>
      {/* banner: the across-the-room verdict */}
      <div className={`rr-rc__banner rr-rc__banner--${v.kind}`}>{v.label}</div>
      {/* The engine's verdict in words: which checks failed, what that means,
          the way forward. Shown only when something did not pass. */}
      {(receipt.outcome?.verdict === 'problems' || receipt.outcome?.verdict === 'warnings') && (
        <div
          className="rr-rc__encode-note"
          role="status"
          data-cut-receipt-outcome={receipt.render_id}
          data-cut-receipt-verdict={receipt.outcome.verdict}
        >
          {receipt.outcome.summary}
          {receipt.outcome.action ? ` ${receipt.outcome.action}` : ''}
        </div>
      )}
      {notMeasured && (
        <div className="rr-rc__encode-note" data-cut-receipt-not-measured={receipt.render_id}>
          Not measured: {notMeasured}.
          {/not installed/.test(notMeasured) && ' Choose Install captions in Settings to measure these checks.'}
        </div>
      )}
      <div className="rr-rc__meta">
        {receipt.render_id} · {fmtDur(receipt.duration_ms)} · {receipt.preset} ·{' '}
        {receipt.output_hash?.replace(/^sha256:/, '').slice(0, 10)}
        {/* The rendered VIDEO is the deliverable — give it a one-click download.
            render.final writes exports/<id>.mp4, served (fenced) on /api/export/*. */}
        {' '}
        <Button
          variant="link"
          size="sm"
          data-cut-action="receipt-download"
          data-cut-receipt-download={receipt.render_id}
          availability={download}
          tooltip="Download the rendered video (.mp4)"
          onClick={() => {
            if (!downloadUrl) return
            setDownloadError(null)
            void editorMedia.download(downloadUrl, `${receipt.render_id}.mp4`).catch((error) => {
              setDownloadError(error instanceof Error ? error.message : 'Cut could not download this video. Try again.')
            })
          }}
        >
          Download video
        </Button>
        {folder && (
          <Button variant="link" size="sm" data-cut-action="receipt-export-folder" data-cut-receipt-export-folder={receipt.render_id} busy={openingFolder}
            onClick={() => void (async () => {
              setFolderNote('')
              if (isTauri()) {
                setOpeningFolder(true)
                try {
                  const reply = await revealExportFolder(receipt.render_id)
                  setFolderNote(reply.message)
                } finally { setOpeningFolder(false) }
              } else {
                try { await writeClipboardText(folder); setFolderNote('Export folder path copied.') }
                catch { setFolderNote('Could not copy the path. Select the path in this receipt and copy it instead.') }
              }
            })()}>
            {isTauri() ? 'Show in folder' : 'Copy folder path'}
          </Button>
        )}
        {downloadError && <span role="alert" data-cut-receipt-download-error>{downloadError}</span>}
      </div>
      {folder && <code className="rr-rc__folder" data-cut-receipt-folder-path={receipt.render_id}>{folder}</code>}
      {folderNote && <p role="status" data-cut-receipt-folder-note={receipt.render_id}>{folderNote}</p>}
      {encode && (
        <div className="rr-rc__encode" data-cut-receipt-encode={receipt.render_id}>
          <span>{encode.text}</span>
          {encode.note && (
            <span className="rr-rc__encode-note" data-cut-receipt-encode-note={receipt.render_id}>
              {encode.note}
            </span>
          )}
          {encode.color && (
            <span className="rr-rc__encode-note" data-cut-receipt-color-note={receipt.render_id}>
              {encode.color}
            </span>
          )}
          {encode.memory && (
            <span className="rr-rc__encode-note" data-cut-receipt-memory-note={receipt.render_id}>
              {encode.memory}
            </span>
          )}
          {encode.detail && (
            <details className="rr-rc__encode-detail">
              <summary data-cut-action="receipt-encode-detail-toggle">Technical detail</summary>
              <code>{encode.detail}</code>
            </details>
          )}
        </div>
      )}
      {receipt.export_checks && (
        <div className="rr-rc__export-checks" data-cut-receipt-export-checks={receipt.render_id}>
          <div className="rr-rc__export-checks-at" data-cut-receipt-checks-at={receipt.render_id}>
            Checks at export{checksTime(receipt.ts)}
          </div>
          <ExportCheckReceiptList
            checks={withoutCommands(receipt.export_checks)}
            onAction={createExportCheckActionHandler({ seek: onSeek, call: dispatchVerb })}
          />
        </div>
      )}
      <ReceiptRerunControl receipt={receipt} />
      {profileEntry && <ProfileRow entry={profileEntry} />}
      {/* The engine's rows stay in the receipt data (agents, Copy details); a person sees each check once, in the list. */}
      <div className="rr-rc__checks">
        {(receipt.export_checks ? [] : gatingChecks(receipt)).map((c) => {
          const waiver = waiverOf(c)
          const unmeasured = isUnmeasured(c)
          const na = notApplicable(c)
          // waived wins the visual: pass=true under the profile, but it must
          // never read as a green pass (amber-muted, measured outcome shown).
          // Not applicable likewise never reads as a pass: muted, "N/A".
          const state = na ? 'na' : unmeasured ? 'unmeasured' : waiver ? 'waived' : typeof c.pass !== 'boolean' ? 'pending' : c.pass ? 'pass' : 'fail'
          const metric = keyMetric(c)
          const isOpen = expanded === c.name
          const evidenceId = `${cardId}-check-${c.name}`
          const seeks = isOpen ? collectSeeks(c.evidence) : []
          return (
            <div key={c.name} className={`rr-check rr-check--${state}`} data-cut-check={c.name} data-cut-check-state={state}>
              <Hint as="button" type="button" className="rr-check__row" data-cut-receipt-check-toggle={c.name} aria-expanded={isOpen} aria-controls={evidenceId} tip={na ? `Not applicable: ${na.reason}` : undefined} onClick={() => setExpanded(isOpen ? null : c.name)}>
                <span className={`rr-dot rr-dot--${state}`} />
                <span className="rr-check__name" data-cut-check-name={c.name}>{checkLabel(c.name)}</span>
                {/* a waived row always shows what was actually measured */}
                {waiver && (
                  <span className={`rr-check__measured rr-check__measured--${waiver.measured_pass ? 'pass' : 'fail'}`}>
                    measured {waiver.measured_pass ? 'PASS' : 'FAIL'}
                  </span>
                )}
                {metric && <span className="rr-check__metric">{metric}</span>}
                <span className={`rr-check__state rr-check__state--${state}`}>{state === 'na' ? 'N/A' : state.toUpperCase()}</span>
              </Hint>
              {isOpen && (
                <div id={evidenceId} className="rr-check__evidence" data-cut-evidence={c.name}>
                  {na && (
                    <div className="rr-check__na-note" data-cut-check-not-applicable={c.name}>
                      Does not apply to this export: {na.reason}
                      {na.appliesWhen ? ` It applies when ${na.appliesWhen}.` : ''}
                    </div>
                  )}
                  {waiver && (
                    <div className="rr-check__waiver-note">
                      Waived for {profileLabel(waiver.waived_by_profile)} content
                      {waiver.waiver_reason ? ` — ${waiver.waiver_reason}` : ''}
                    </div>
                  )}
                  {seeks.length > 0 && (
                    <div className="rr-check__seeks">
                      {seeks.map((s, i) => (
                        <TemporalPoint
                          key={`${s.label}-${i}`}
                          atMs={s.ms}
                          className="rr-seek"
                          data={{ 'data-cut-seek': String(s.ms) }}
                          onActivate={onSeek}
                        >
                          {s.label} @ {fmtTc(s.ms)}
                        </TemporalPoint>
                      ))}
                    </div>
                  )}
                  <pre className="rr-check__json">
                    {JSON.stringify(unmeasured ? { details: c.details, evidence: c.evidence } : c.evidence ?? c.details ?? null, null, 1)}
                  </pre>
                </div>
              )}
            </div>
          )
        })}
      </div>
      <JudgeSection judge={receipt.judge} onSeek={onSeek} />
    </div>
  )
}

// ---------------------------------------------------------------------------
// footage_profile metadata row — documents which profile interpreted the
// battery + the auto-detect proposal. Never gates; rendered as fact (mono),
// distinct from check rows (and excluded from the [data-cut-check] count).
// ---------------------------------------------------------------------------

function profileLabel(profile: string | undefined): string {
  return profile === 'talking_head' ? 'Talking head' : profile === 'silent_screen_demo' ? 'Screen demo' : profile ?? '—'
}

function ProfileRow({ entry }: { entry: CheckResult }) {
  const d = isObject(entry.details) ? entry.details : null
  const activeProfile = d ? stringProp(d, 'active_profile') : undefined
  const selection = d ? stringProp(d, 'selection') : undefined
  const proposedProfile = d ? stringProp(d, 'proposed_profile') : undefined
  const evidence = isObject(entry.evidence) ? entry.evidence : null
  const reasonsValue = evidence ? Reflect.get(evidence, 'proposal_reasons') : null
  const reasons = Array.isArray(reasonsValue) ? reasonsValue.filter((r): r is string => typeof r === 'string') : []
  const proposes = proposedProfile && proposedProfile !== activeProfile ? proposedProfile : null
  return (
    <Hint as="div"
      className="rr-rc__profile"
      data-cut-profile={activeProfile ?? 'unknown'}
      tip={reasons?.length ? ['Auto-detect:', ...reasons].join('\n') : undefined}
    >
      Content type for quality checks: {profileLabel(activeProfile)} ({selection ?? '—'})
      {proposes && <span className="rr-rc__profile-proposal"> · Auto-detect proposes {profileLabel(proposes)}</span>}
    </Hint>
  )
}

// ---------------------------------------------------------------------------
// Judge section (verify.judge / RenderReceipt.judge). Honest statuses only:
// completed renders the real verdict; not_run stays a dashed stub; error is
// red with the cause. The verdict NEVER merges into the deterministic banner —
// instruments own measured verdicts, the judge owns perception (verification contract).
// ---------------------------------------------------------------------------

function JudgeSection({ judge, onSeek }: { judge: JudgeEnvelope | null | undefined; onSeek: (atMs: number) => void }) {
  const [open, setOpen] = useState(false)
  const bodyId = useId()
  if (!judge || judge.status === 'not_run') {
    // D42: no completed review: one sentence and the step (the review is asked for on the Quality checks tab).
    return (
      <EmptyState
        form="lane"
        variant="no-content"
        className="rr-rc__judge rr-rc__judge--stub"
        data-cut-judge="not_run"
        text={judge?.not_run_reason ? `No visual review yet: ${judge.not_run_reason}` : 'No visual review yet.'}
        action={<Button variant="secondary" size="sm" data-cut-action="review-open-qc" onClick={() => document.dispatchEvent(new CustomEvent('cut:open-review-tab', { detail: 'qc' }))}>Open Quality checks</Button>}
      />
    )
  }
  if (judge.status === 'error') {
    return (
      <div className="rr-rc__judge rr-rc__judge--error" data-cut-judge="error">
        The visual review failed: {String(judge.reason ?? judge.not_run_reason ?? 'the reviewer could not finish')}
      </div>
    )
  }
  const review = judge.review
  if (!review) {
    // completed without a review payload — defensive; still never pass-like.
    return (
      <div className="rr-rc__judge rr-rc__judge--stub" data-cut-judge="empty">
        This render has no visual review attached.
      </div>
    )
  }
  const verdict = review.verdict
  const vKind = verdict === 'pass' ? 'pass' : verdict === 'fail' ? 'fail' : 'review'
  const issues = review.issues ?? []
  // backend/cost line: model · frames · senses · $cost · wall time
  const b = judge.backend
  const cli = judge.cli
  const costLine = [
    b?.model ?? b?.name,
    typeof b?.frames_sent === 'number' ? `${b.frames_sent} frames` : null,
    b ? senseLabel(b.listened) : null,
    typeof cli?.accounting_cost_usd === 'number' ? `$${cli.accounting_cost_usd.toFixed(2)}` : null,
    typeof cli?.duration_ms === 'number' ? fmtDur(cli.duration_ms) : null,
  ]
    .filter(Boolean)
    .join(' · ')

  return (
    <div className="rr-judge" data-cut-judge={verdict}>
      <button type="button" className="rr-judge__head" data-cut-receipt-judge-toggle aria-expanded={open} aria-controls={bodyId} onClick={() => setOpen((o) => !o)}>
        <span className={`rr-judge__badge rr-judge__badge--${vKind}`}>
          Visual review: {verdict === 'needs_review' ? 'NEEDS REVIEW' : verdict.toUpperCase()}
        </span>
        {typeof review.confidence === 'number' && (
          <span className="rr-judge__conf">{review.confidence.toFixed(2)} confidence</span>
        )}
        {issues.length > 0 && <span className="rr-judge__count">{issues.length} issue{issues.length > 1 ? 's' : ''}</span>}
        <span className="rr-judge__chev"><Icon name={open ? 'chevronDown' : 'chevronRight'} size={14} /></span>
      </button>
      {costLine && <div className="rr-judge__backend">{costLine}</div>}
      {open && (
        <div id={bodyId} className="rr-judge__body">
          {review.summary && <div className="rr-judge__summary">{review.summary}</div>}
          {issues.map((iss: JudgeIssue, i: number) => (
            <div key={i} className="rr-judge__issue" data-cut-judge-issue={i}>
              <div className="rr-judge__issue-head">
                <span className={`rr-judge__sev rr-judge__sev--${iss.severity ?? 'minor'}`}>{iss.severity ?? 'minor'}</span>
                {iss.kind && <span className="rr-judge__kind">{iss.kind}</span>}
                {typeof iss.at_ms === 'number' && (
                  <TemporalPoint atMs={iss.at_ms} className="rr-seek" data={{ 'data-cut-seek': String(iss.at_ms) }} onActivate={onSeek}>
                    @ {fmtTc(iss.at_ms)}
                  </TemporalPoint>
                )}
              </div>
              {iss.evidence && <div className="rr-judge__evidence">{iss.evidence}</div>}
              {iss.suggested_fix && <div className="rr-judge__fix">fix: {iss.suggested_fix}</div>}
            </div>
          ))}
          {issues.length === 0 && <div className="rr-judge__noissues">no issues raised</div>}
        </div>
      )}
    </div>
  )
}
