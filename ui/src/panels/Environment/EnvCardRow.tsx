import { messageWithNextStep } from '../../lib/jobFailureText'
import { useState } from 'react'
import { useSettingsCardArrival } from './useSettingsCardArrival'
import { displayMediaPath } from '../../lib/mediaPath'
import { callVerb } from '../../lib/client'
import {
  cardLabel,
  ffmpegDownloadOffer, ffmpegInstalledDownloadHint,
  ffmpegSetupGuide,
  ffmpegVersionAdvice,
  fetchTool,
  hasFetchAction,
  hasMatteSetupAction,
  hasSetupAction,
  needsManualFfmpegSetup,
  premiumMatteAvailability,
  environmentCardStatus,
  setupMatte,
  setupPerception,
  unavailableFeatures,
  type DoctorCard,
} from '../../lib/doctor'
import { Availability, availabilitySentence, useAvailability, useControl, type ControlAnswer } from '../../lib/availability'
import { pickFfmpeg } from '../../lib/tauri'
import { Badge, Button } from '../../ds/controls'
import { Card, Disclosure, FactList } from '../../ds/containers'
import { Notice, Progress } from '../../ds/feedback'
import { personSafeHint } from './settingsModel'
import { encoderSizeRows, softwareExportHint } from './gpuHint'
import FfmpegSetupGuide, { FfmpegLicenceNote } from './FfmpegSetupGuide'
import NeededFor from './NeededFor'
import type { RequirementTool } from '../../lib/doctor'
import { ServiceRuntimeActions, ServiceRuntimeDetail } from './ServiceRuntime'
import { SttModelControl } from './SttModelControl'
import { isModelAwaitingDownload, perceptionCardHint, perceptionSetupTooltip, perceptionTierLabel } from './perceptionCardCopy'
import { useEnvironmentSetupJob } from './useEnvironmentSetupJob'
import { PREMIUM_LICENCE_NAME, PremiumLicencePointer } from '../../components/PremiumLicencePointer'
import { ToolLicenceNotes } from './ToolLicenceNotes'
export function ffmpegFailureText(error: { message?: string | null; suggested_action?: string | null } | null | undefined): string {
  return messageWithNextStep(error, 'Could not change the video tool.')
}
/** Status -> display token (label + color class). Fixed family semantics. */
function statusChip(card: DoctorCard): { label: string; cls: string } {
  const status = environmentCardStatus(card)
  if (ffmpegVersionAdvice(card)) {
    return { label: 'Works, older than tested', cls: `env-st--${status}` }
  }
  if (card.id === 'gpu-encode' && card.details?.ffmpeg_missing === true) {
    return { label: 'Needs setup', cls: 'env-st--missing' }
  }
  if (card.id === 'gpu-encode') {
    return status === 'ok' && card.details?.hardware_available === true
      ? { label: 'Ready', cls: 'env-st--ok' }
      : card.details?.hardware_available === true
        ? { label: 'Needs attention', cls: 'env-st--degraded' }
        : { label: 'Ready', cls: 'env-st--ok' }
  }
  if (card.id === 'matte_premium' && card.details?.installed !== true && premiumMatteAvailability(card) === 'hardware-unavailable') {
    return { label: 'Not supported on this system', cls: 'env-st--unknown' }
  }
  if (status === 'unknown') {
    if (card.kind === 'tool') return { label: 'Unverified', cls: 'env-st--unknown' }
    return card.kind === 'service'
      ? { label: 'Not connected', cls: 'env-st--unknown' }
      : { label: 'Check again', cls: 'env-st--unknown' }
  }
  switch (status) {
    case 'ok':
      return { label: 'Ready', cls: 'env-st--ok' }
    case 'degraded':
      return { label: 'Needs attention', cls: 'env-st--degraded' }
    case 'missing':
    default:
      return card.kind === 'service'
        ? { label: 'Not connected', cls: 'env-st--unknown' }
        : { label: 'Needs setup', cls: 'env-st--missing' }
  }
}
function compactFact(card: DoctorCard): string | null {
  if (card.id === 'gpu-encode' && card.details?.ffmpeg_missing === true) return null
  if (card.id === 'gpu-encode') {
    return card.details?.hardware_available === true ? 'GPU acceleration' : 'Software export'
  }
  if (card.kind === 'disk' && card.details?.free_human != null) {
    return `${String(card.details.free_human)} free`
  }
  return null
}

export function compactHint(card: DoctorCard): string | null {
  const status = environmentCardStatus(card)
  if (card.id === 'playback') return personSafeHint(card)
  const advice = ffmpegVersionAdvice(card)
  if (advice) {
    const missing = unavailableFeatures(card)
    return `${advice.message} ${advice.upgrade}${missing.length > 0 ? ` Not available with this build: ${missing.join(', ')}.` : ''}`
  }
  if (card.id === 'matte_premium') {
    const availability = premiumMatteAvailability(card)
    if (availability === 'ready') return null
    if (availability === 'missing') return 'Install Premium for cleaner edges and picking the subject with a click.'
    if (availability === 'hardware-unavailable') return card.hint || (card.details?.installed === true ? 'Premium is installed, but this computer cannot run it. Use Standard background removal instead.' : 'This computer cannot run Premium background removal. Standard background removal works instead.')
    if (availability === 'unverified') return card.hint || 'Premium could not be checked on this computer. Re-scan before using it.'
    return card.hint || 'Premium could not be prepared. Review the diagnostic hint and re-scan.'
  }
  if (card.kind === 'judge') {
    if (card.details?.judge_ready === false) {
      const reason = typeof card.details?.availability_reason === 'string'
        ? card.details.availability_reason
        : 'This agent cannot review exports right now.'
      return `${reason} Re-scan to check again. Agent Chat is checked separately.`
    }
    if (card.details?.judge_ready !== true && status !== 'missing') {
      return 'Could not check whether this agent can review exports. Re-scan to try again; Agent Chat is checked separately.'
    }
  }
  if (card.id === 'gpu-encode' && card.details?.ffmpeg_missing === true) {
    return card.hint || 'Exports need video processing first.'
  }
  if (card.id === 'gpu-encode') {
    if (status === 'ok' && card.details?.hardware_available === true) return null
    if (card.details?.hardware_available === true) return 'Check again or choose a working video tool if faster exports are not available.'
    return softwareExportHint(card.details)
  }
  if (card.kind === 'service' || status === 'ok' || status === 'unknown') return null
  if (card.id === 'ffmpeg' && card.details?.download_would_not_change_selection === true) return ffmpegInstalledDownloadHint(card)
  if (card.id === 'ffmpeg' && status === 'degraded' && unavailableFeatures(card).length > 0) {
    return `Works for editing and export. Not available with this build: ${unavailableFeatures(card).join(', ')}.`
  }
  if (card.id === 'ffmpeg' && card.details?.chosen_missing === true && typeof card.hint === 'string' && card.hint.trim().length > 0) {
    return card.hint
  }
  if (card.id === 'ffmpeg' && needsManualFfmpegSetup(card)) {
    return ffmpegDownloadOffer(card)
      ? 'Needed to import, preview, and export. Download it, or use another way below.'
      : 'Needed to import, preview, and export. Follow these steps, then click Check again.'
  }
  if (card.id === 'ffmpeg') return 'Install video processing so imports, previews, and exports work.'
  if (card.id === 'ffprobe') return 'Comes with video processing. Set that up and this follows.'
  if (card.id === 'perception') return perceptionCardHint(card)
  if (card.id === 'vc-runtime') return 'Captions on Windows need it first. Install gets it from Microsoft; Windows asks for administrator permission.'
  if (card.id === 'matte') return 'Install the standard cutout model for on-device background removal.'
  if (status === 'degraded') return 'Re-scan or set this up again if the feature does not work.'
  return 'Set this up only if you need this feature.'
}

function advancedRows(card: DoctorCard): Array<[string, string]> {
  const rows: Array<[string, string]> = []
  if (card.version) rows.push(['Version', card.version])
  if (card.source && card.source !== 'missing') rows.push(['Source', card.source])
  if (card.kind === 'perception' && card.details?.tier)
    rows.push(['Tier', perceptionTierLabel(String(card.details.tier))])
  if (card.kind === 'service') {
    if (card.details?.model != null) rows.push(['Model', String(card.details.model)])
    rows.push(['Runner', card.details?.runner_available ? 'available' : 'not found'])
    if (card.details?.endpoint != null) rows.push(['Endpoint', String(card.details.endpoint)])
    rows.push(['Secret', card.details?.secret_set ? 'set' : 'none'])
  }
  if (card.id === 'perception') {
    if (card.details?.python != null) rows.push(['Runtime', displayMediaPath(String(card.details.python))])
  }
  const why = card.id === 'ffmpeg' ? (card.details?.selection as { text?: unknown } | undefined)?.text : undefined
  if (typeof why === 'string') rows.push(['Why this ffmpeg', why])
  if (card.id === 'vc-runtime') {
    if (Array.isArray(card.details?.needed_by)) rows.push(['Needed by', card.details.needed_by.join(', ')])
    if (typeof card.details?.official_page === 'string') rows.push(['From Microsoft', card.details.official_page])
    rows.push(['Uninstalling ShellX Cut', 'keeps it (it belongs to Windows)'])
  }
  if (card.id === 'gpu-encode') {
    if (card.details?.override_setting != null) rows.push(['Selected ffmpeg', displayMediaPath(String(card.details.override_setting))])
    if (card.details?.resolved != null) rows.push(['Resolved ffmpeg', displayMediaPath(String(card.details.resolved))])
    if (typeof card.details?.hardware_detail === 'string') rows.push(['ffmpeg said', card.details.hardware_detail])
    rows.push(...encoderSizeRows(card.details))
  }
  const hint = card.id === 'playback' ? null : personSafeHint(card)
  if (hint) rows.push(['Diagnostic hint', hint])
  return rows
}

function AdvancedDetails({ card, rows }: { card: DoctorCard; rows: Array<[string, string]> }) {
  if (rows.length === 0) return null
  return (
    <Disclosure
      variant="details"
      keepMounted
      title="Advanced details"
      className="env-advanced"
      data-cut-env-advanced-toggle={card.id}
      containerProps={{ 'data-cut-env-advanced': card.id }}
    >
      <FactList className="env-advanced-list" data-cut-env-advanced-list={card.id} items={rows.map(([k, v]) => ({ key: `${k}:${v}`, label: k, value: v, mono: true }))} />
    </Disclosure>
  )
}

const BADGE_STATUS: Record<string, 'success' | 'review' | 'error' | 'neutral'> = {
  'env-st--ok': 'success', 'env-st--degraded': 'review', 'env-st--missing': 'error', 'env-st--unknown': 'neutral',
}

export default function EnvCardRow({
  card,
  os,
  arch,
  onChanged,
  includedInDownload = false,
  requirements = [],
}: {
  card: DoctorCard
  os: string
  arch: string
  onChanged: () => void
  includedInDownload?: boolean
  /** Registry entries this card reports, for its "Needed for" line. */
  requirements?: RequirementTool[]
}) {
  const { title, role } = cardLabel(card)
  const rowRef = useSettingsCardArrival<HTMLElement>(card.id, title, role)
  const presentationStatus = environmentCardStatus(card)
  const chip = statusChip(card)
  const gpuSoftwareOnly = card.id === 'gpu-encode' && card.details?.hardware_available !== true
  const setupKind = card.id === 'matte' || card.id === 'matte_premium' ? 'setup_matte' : card.id === 'perception' ? 'setup_perception' : undefined
  const { job, runJob } = useEnvironmentSetupJob(onChanged, setupKind)
  const setupAction = `environment-setup-${card.id}`
  const setupAnswer = useControl(setupAction, { 'operation.running': job.busy })
  const setupAvailability = setupAnswer.state === 'ready' ? setupAnswer : { ...setupAnswer, reason: job.err ?? setupAnswer.reason }
  const overrideSetting = card.id === 'gpu-encode' ? ((card.details?.override_setting as string | null) ?? null) : null
  const chosenMissing = card.id === 'gpu-encode' && card.details?.chosen_missing === true
  const [ffBusy, setFfBusy] = useState(false)
  const [ffNote, setFfNote] = useState<string | null>(null)
  const [serviceSetupOpen, setServiceSetupOpen] = useState(false)
  const fetchAvailable = !includedInDownload && hasFetchAction(card, os, arch)
  const offer = fetchAvailable ? ffmpegDownloadOffer(card) : null
  const fact = compactFact(card)
  const hint = includedInDownload && card.status === 'missing' ? 'Included in the Video processing download.' : compactHint(card)
  const details = advancedRows(card)
  const setFfmpeg = async (path: string | null) => {
    setFfBusy(true); setFfNote(null)
    try {
      const r = await callVerb('system.set_ffmpeg', { path })
      if (!r.ok) { setFfNote(ffmpegFailureText(r.error)); return }
      if (path && (r.result as { restart_required?: boolean })?.restart_required) {
        setFfNote('Set — restart ShellX Cut to apply.')
      }
      onChanged()
    } catch {
      setFfNote('Could not reach the program. Check the connection and try again.')
    } finally { setFfBusy(false) }
  }
  const chooser = useAvailability('shell.desktop')
  const onChangeFfmpeg = async () => {
    if (chooser.state === 'absent') { setFfNote(availabilitySentence('shell.desktop')); return }
    const p = await pickFfmpeg()
    if (p) await setFfmpeg(p)
  }
  const onDownload = () => void runJob(() => fetchTool(card.id === 'vc-runtime' ? 'vc-runtime' : 'ffmpeg'), 'could not start the download')
  const onSetupPerception = () => void runJob(() => setupPerception(), 'could not start captions install')
  const onSetupMatte = () => void runJob(() => setupMatte(card.id === 'matte_premium' ? 'matanyone' : 'rvm'), 'could not start background-removal setup')
  const openServiceSetup = () => setServiceSetupOpen(true)
  const premiumUnsupported = card.id === 'matte_premium' && premiumMatteAvailability(card) === 'hardware-unavailable'
  const cardAvailability: ControlAnswer | undefined = premiumUnsupported
    ? { state: 'not-now', rule: 'drawers.matte-premium-unsupported', reason: hint ?? 'This computer cannot run Premium background removal.' }
    : undefined
  const cardStatus = premiumUnsupported ? undefined : ({ ok: 'ok', degraded: 'review', missing: 'error' } as Record<string, 'ok' | 'review' | 'error'>)[presentationStatus]
  return (
    <Card
      ref={rowRef}
      tabIndex={-1}
      variant={cardStatus ? 'status' : 'standard'}
      status={cardStatus}
      availability={cardAvailability}
      className={card.kind === 'service' ? undefined : `env-row env-row--${gpuSoftwareOnly || premiumUnsupported ? 'unknown' : presentationStatus}`}
      data-cut-env-card={card.id}
      data-cut-env-status={presentationStatus}
      title={<span className="env-row-title" data-cut-env-title={card.id}>{title}</span>}
      badge={<Badge status={BADGE_STATUS[chip.cls.replace(/^env-st /, '')] ?? 'neutral'} data-cut-env-statuschip={presentationStatus}>{chip.label}</Badge>}
      actions={(
      <div className="env-row-action">
        <ServiceRuntimeActions
          card={card}
          busy={job.busy}
          onOpenSetup={openServiceSetup}
        />
        {fetchAvailable && (
          <Button
            size="sm"
            data-cut-action={setupAction}
            data-cut-env-download={card.id}
            availability={setupAvailability}
            onClick={onDownload}
            tooltip={
              card.id === 'vc-runtime'
                ? "Download Microsoft's installer from Microsoft and run it (Windows asks for administrator permission)"
                : offer ? `Download FFmpeg from ${offer.publisher}` : 'Download verified video-processing tools'
            }
          >
            {card.id === 'vc-runtime' ? 'Install' : 'Download'}
          </Button>
        )}
        {hasSetupAction(card) && (
          <Button
            size="sm"
            data-cut-action={setupAction}
            data-cut-env-setup-perception={card.id}
            availability={setupAvailability}
            tooltip={perceptionSetupTooltip(card)}
            onClick={onSetupPerception}
          >
            {isModelAwaitingDownload(card) ? 'Download model' : 'Install captions'}
          </Button>
        )}
        {hasMatteSetupAction(card) && (
          <Button
            size="sm"
            data-cut-action={setupAction}
            data-cut-env-setup-matte={card.id}
            availability={setupAvailability}
            onClick={onSetupMatte}
            tooltip={card.id === 'matte_premium'
              ? `Install cleaner background removal (separate license: ${PREMIUM_LICENCE_NAME})`
              : 'Install standard background removal (~14 MB, runs on your device)'}
          >
            {card.id === 'matte_premium' ? 'Install premium' : 'Install (~14 MB)'}
          </Button>
        )}
        {!job.busy && card.kind !== 'service' && presentationStatus === 'unknown' && (
          <Button
            size="sm"
            data-cut-env-rescan={card.id}
            onClick={onChanged}
            tooltip="The last check timed out. Check this dependency again."
          >
            {card.kind === 'tool' ? 'Check again' : 'Re-scan'}
          </Button>
        )}
      </div>
      )}
    >
      {role && <span className="env-row-role" data-cut-env-service-outcome={card.kind === 'service' ? card.id : undefined}>{role}</span>}
      {fact && <div className="env-row-facts"><span className="env-fact env-fact--summary" data-cut-env-fact>{fact}</span></div>}

      <ServiceRuntimeDetail
        card={card}
        open={serviceSetupOpen}
        onOpenChange={setServiceSetupOpen}
        onChanged={onChanged}
      />

      <NeededFor cardId={card.id} tools={requirements} />

      {hint || job.busy || job.err || details.length > 0 ? (
        <div className="env-row-detail">
          {hint && !job.busy && !job.err && (
            <Notice tone="info" form="inline" className="env-card-hint" data-cut-env-hint>{hint}</Notice>
          )}
          {job.busy && (
            <Progress
              wrapLabel
              className="env-card-progress"
              data-cut-env-progress={job.pct ?? 0}
              value={job.pct ?? 0}
              label={job.msg ?? 'Installing'}
            />
          )}
          {job.err && <Notice tone="error" form="inline" className="env-card-err" data-cut-env-error>{job.err}</Notice>}
          <AdvancedDetails card={card} rows={details} />
        </div>
      ) : null}

      {fetchAvailable && (card.id === 'ffmpeg' || card.id === 'ffprobe') && <FfmpegLicenceNote offer={offer} />}
      <ToolLicenceNotes card={card} os={os} arch={arch} busy={job.busy} />
      {needsManualFfmpegSetup(card) && (() => {
        const guide = ffmpegSetupGuide(card)
        return guide ? <FfmpegSetupGuide guide={guide} onChanged={onChanged} otherWays={!!offer} /> : null
      })()}

      <SttModelControl card={card} onChanged={onChanged} />
      {card.id === 'gpu-encode' && (
        <div className="env-row-detail env-ff" data-cut-env-ffmpeg-control>
          {typeof card.details?.enable_help === 'string' && (
            <Disclosure variant="details" title="How to enable faster exports" data-cut-env-gpu-help-toggle containerProps={{ 'data-cut-env-gpu-help': '' }}>
              <p className="env-disclosure-body">{String(card.details.enable_help)}</p>
            </Disclosure>
          )}
          <div className="env-ff-row">
            <span className="env-ff-label">
              {overrideSetting ? (chosenMissing ? 'Chosen video tool missing' : 'Custom video tool selected') : 'Video tool: automatic'}
            </span>
            {(!overrideSetting || chosenMissing) && (
              <Availability rule="shell.desktop">
                <Button size="sm" data-cut-action="settings-video-tool-change" data-cut-env-ffmpeg-change
                  busy={ffBusy} onClick={() => void onChangeFfmpeg()}
                  tooltip="Choose a different video-processing tool">Choose tool…</Button>
              </Availability>
            )}
            {overrideSetting && (
              <Button size="sm" data-cut-env-ffmpeg-auto busy={ffBusy} onClick={() => void setFfmpeg(null)}>Use automatic</Button>
            )}
          </div>
          {ffNote && <div className="env-ff-note" data-cut-env-ffmpeg-note>{ffNote}</div>}
        </div>
      )}

      {card.id === 'matte_premium' && premiumMatteAvailability(card) === 'missing' && (
        <div className="env-row-detail env-ff" data-cut-env-matte-consent>
          <PremiumLicencePointer className="env-ff-note" />
        </div>
      )}
    </Card>
  )
}
