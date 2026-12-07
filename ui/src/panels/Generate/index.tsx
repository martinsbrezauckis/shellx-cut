// panels/Generate — the "Generate (AI)" surface for assets.generate.
//
// Role: the human UI for the agent-only assets.generate verb — generate an
// image or short video from a text prompt via the USER'S OWN Codex, Grok, or
// Antigravity CLI, and
// import the result straight into the open project as a normal asset (it lands in
// the Assets tray). Makes the agent-only verb a discoverable user feature in the
// LEFT sidebar beside Assets/Library.
//
// PAID-GEN GUARD (critical — this spends real money): assets.generate runs the
// user's OWN generation CLI, which can incur provider cost / need sign-in. So the
// Generate button is a TWO-STEP arm-then-confirm control: the first click ARMS it
// (the button becomes an explicit "Confirm — run my CLI" with a cost warning), the
// second click actually dispatches the verb. The warning copy states plainly that
// it generates via the user's own CLI/credits. No generation can fire on a single
// stray click.
//
// HONEST degradation mirrors the verb: an empty prompt, unsupported kind, or an
// absent/un-signed-in CLI fails the queued job with a structured reason (NEVER a
// fake asset). We surface that reason; success names the imported asset id.
//
// Provider work runs through the persisted job queue. The panel polls the active
// job, survives a remount through localStorage, and exposes explicit cancellation.
//
// Caller: GenerateTemplatesWorkspace in LeftPanel (mounted as the Generate tab).
// This surface is deliberately embedded; the former direct-mount modal branch had
// no product caller and exposed a Close action that users and agents could never
// reach. Deps: lib/client (callVerb), generate.css (its own styles).

import { useOfflineMedia } from '../../app/OfflineMediaContext'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  callVerb,
  mediaClipTimelineDurationMs,
  type AssetsGenerateJobResult,
  type AssetsGenerateResult,
  type GeneratedAssetRecord,
  type GeneratedAssetPlacement,
  type Project,
  type VerbArgs,
} from '../../lib/client'
import { baseVideoTrackId } from '../../lib/layerStack'
import { Icon } from '../../icons'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { AvailabilityGroup } from '../../lib/availability'
import { Button, Segmented } from '../../ds/controls'
import { Select, TextArea } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { renderNoProject } from '../GenerateTemplates/NoProjectState'
import GenerationHistory from './GenerationHistory'
import { RequestOptions, RunControls, type PlacementMode } from './GenerateControls'
import { generationHistoryMatchesScope, generationJobStorageKey, generationProjectKey, readStoredGenerationJob, type StoredGenerationJob } from './generationProjectScope'
import { GenerateRequestScopeGuard } from '../GenerateTemplates/generateRequestScope'
import './generate.css'

export interface GenerateDrawerProps {
  project: Project | null
  projectScope: number
  playheadMs?: number
  selectedClipId?: string | null
  /** Refresh the project snapshot after a successful import (so the new asset shows
   *  in the Assets tray immediately). Wired to App.resync. */
  onGenerated?: () => void
}

/** assets.generate provider: codex = gpt-image (image only); grok = grok-imagine
 *  (image + video); Antigravity = agy (image only). The kind toggle is
 *  constrained to what the provider supports. */
type Provider = 'codex' | 'grok' | 'antigravity'
type Kind = 'image' | 'video'
type RetryPlacement = { mode: 'replace'; target_clip: string }
const GENERATION_JOB_STORED_EVENT = 'cut:generate-job-stored'

const PROVIDERS: { id: Provider; label: string; kinds: Kind[] }[] = [
  { id: 'codex', label: 'Codex — gpt-image (images)', kinds: ['image'] },
  { id: 'grok', label: 'Grok — grok-imagine (images + video)', kinds: ['image', 'video'] },
  { id: 'antigravity', label: 'Antigravity — agy (images)', kinds: ['image'] },
]

function selectedVideoMedia(project: Project | null, clipId?: string | null) {
  if (!project || !clipId) return null
  for (const track of project.tracks) {
    if (track.kind !== 'video') continue
    const clip = track.clips.find((item) => 'id' in item && item.id === clipId)
    if (!clip || !('asset' in clip)) continue
    return {
      clipId,
      trackId: track.id,
      locked: track.locked === true,
      durationMs: 'speed_ramp' in clip && clip.speed_ramp ? undefined : mediaClipTimelineDurationMs(clip),
    }
  }
  return null
}

function retryFromPlacement(placement?: GeneratedAssetPlacement | null): RetryPlacement | null {
  return placement?.target_clip ? { mode: 'replace', target_clip: placement.target_clip } : null
}

function providerFromInput(value: string, fallback: Provider): Provider {
  for (const provider of PROVIDERS) {
    if (provider.id === value) return provider.id
  }
  return fallback
}

export default function GenerateDrawer({
  project,
  projectScope,
  playheadMs = 0,
  selectedClipId,
  onGenerated,
}: GenerateDrawerProps) {
  const [provider, setProvider] = useState<Provider>('codex')
  const [kind, setKind] = useState<Kind>('image')
  const [prompt, setPrompt] = useState('')
  const [model, setModel] = useState('')
  const [references, setReferences] = useState<string[]>([])
  const [variation, setVariation] = useState<string | null>(null)
  const [placementMode, setPlacementMode] = useState<PlacementMode>('asset')
  const [insertTrack, setInsertTrack] = useState('')
  const [insertDurationMs, setInsertDurationMs] = useState(5000)
  const [retryPlacement, setRetryPlacement] = useState<RetryPlacement | null>(null)
  const [selectedAssetId, setSelectedAssetId] = useState<string | null>(null)
  const [historyBusy, setHistoryBusy] = useState(false)
  const [history, setHistory] = useState<GeneratedAssetRecord[]>([])
  const [historyLoading, setHistoryLoading] = useState(false)
  const [busy, setBusy] = useState(false)
  // Two-step paid-gen guard: false = idle, true = ARMED (next click actually runs
  // the user's CLI). Any edit to the prompt/provider/kind disarms it again, so the
  // confirm always reflects exactly what is about to be generated.
  const [armed, setArmed] = useState(false)
  const [errState, setErrState] = useState<{ message: string; code: string | null } | null>(null)
  const err = errState?.message ?? null
  const errCode = errState?.code ?? null
  // A failure shows its message only; the engine's code stays on the notice for the agent and the tests.
  const setErr = useCallback((message: string | null, code: string | null = null) => {
    setErrState(message === null ? null : { message, code })
  }, [])
  const [note, setNote] = useState<string | null>(null)
  const [jobId, setJobId] = useState<string | null>(null)
  const [jobStorageRevision, setJobStorageRevision] = useState(0)
  const [phase, setPhase] = useState('')
  const activeJobRef = useRef<string | null>(null)
  const activeRetryRef = useRef<RetryPlacement | null>(null)
  const pollTimer = useRef<number | null>(null)
  const generationRequestGuard = useRef(new GenerateRequestScopeGuard(projectScope))
  const historyRequestGuard = useRef(new GenerateRequestScopeGuard(projectScope))
  generationRequestGuard.current.setProjectScope(projectScope)
  historyRequestGuard.current.setProjectScope(projectScope)
  const currentProjectScopeRef = useRef(projectScope)
  currentProjectScopeRef.current = projectScope
  const historyOwnerScopeRef = useRef<number | null>(null)
  if (historyOwnerScopeRef.current !== projectScope) historyOwnerScopeRef.current = null
  const projectKey = generationProjectKey(project, projectScope)
  const currentProjectKeyRef = useRef(projectKey)
  currentProjectKeyRef.current = projectKey
  const mountedRef = useRef(false)
  useEffect(() => {
    mountedRef.current = true
    generationRequestGuard.current.setProjectScope(currentProjectScopeRef.current)
    historyRequestGuard.current.setProjectScope(currentProjectScopeRef.current)
    return () => {
      mountedRef.current = false
      generationRequestGuard.current.setProjectScope(Number.MIN_SAFE_INTEGER)
      historyRequestGuard.current.setProjectScope(Number.MIN_SAFE_INTEGER)
      activeJobRef.current = null
      if (pollTimer.current) window.clearTimeout(pollTimer.current)
    }
  }, [])
  useEffect(() => {
    const onStored = (event: Event) => {
      const ownerKey = (event as CustomEvent<{ projectKey: string }>).detail?.projectKey
      if (mountedRef.current && ownerKey === currentProjectKeyRef.current) {
        setJobStorageRevision((current) => current + 1)
      }
    }
    window.addEventListener(GENERATION_JOB_STORED_EVENT, onStored)
    return () => window.removeEventListener(GENERATION_JOB_STORED_EVENT, onStored)
  }, [])
  const hasProject = !!project
  const videoTracks = useMemo(
    () => project?.tracks.filter((track) => track.kind === 'video') ?? [],
    [project],
  )
  const selectedMedia = useMemo(
    () => selectedVideoMedia(project, selectedClipId),
    [project, selectedClipId],
  )
  const selectedReplaceReady = !!selectedMedia && !selectedMedia.locked
  const preferredInsertTrack = project
    ? baseVideoTrackId(project.tracks) ?? videoTracks[0]?.id ?? ''
    : ''
  const insertTrackReady = videoTracks.some((track) => track.id === insertTrack && track.locked !== true)
  const { offlineAssetIds, changedAssetIds, healthKnown } = useOfflineMedia()
  const historyScope = project
    ? `${project.name}\u0000${Object.entries(project.assets ?? {}).map(([id, asset]) => `${id}:${asset.hash}:${asset.path}`).sort().join('\u0000')}\u0000${healthKnown}:${[...offlineAssetIds].sort().join(',')}:${[...changedAssetIds].sort().join(',')}`
    : ''

  const meta = PROVIDERS.find((p) => p.id === provider)!

  // Keep the kind valid for the selected provider (Codex and Antigravity = image only).
  useEffect(() => {
    if (!meta.kinds.includes(kind)) setKind(meta.kinds[0])
  }, [provider]) // eslint-disable-line react-hooks/exhaustive-deps

  // Editing any generation input disarms the confirm — you must re-confirm the exact
  // thing you're about to pay to generate.
  const disarm = () => {
    setArmed(false)
    setRetryPlacement(null)
  }

  useEffect(() => {
    if (videoTracks.some((track) => track.id === insertTrack && track.locked !== true)) return
    const preferred = videoTracks.find((track) => track.id === preferredInsertTrack && track.locked !== true)
      ?? videoTracks.find((track) => track.locked !== true)
    setInsertTrack(preferred?.id ?? '')
  }, [project, insertTrack, preferredInsertTrack, videoTracks])

  const refreshHistory = useCallback(async () => {
    const request = historyRequestGuard.current.begin()
    if (!hasProject) {
      setHistory([])
      setHistoryLoading(false)
      return
    }
    setHistoryLoading(true)
    try {
      const response = await callVerb('assets.generated_list', { limit: 100 })
      if (!historyRequestGuard.current.isCurrent(request)) return
      setHistory(response.ok ? response.result?.items ?? [] : [])
      historyOwnerScopeRef.current = projectScope
    } catch {
      if (!historyRequestGuard.current.isCurrent(request)) return
      setHistory([])
    } finally {
      if (historyRequestGuard.current.isCurrent(request)) setHistoryLoading(false)
    }
  }, [hasProject, projectScope])

  useEffect(() => {
    historyOwnerScopeRef.current = null
    setHistory([])
    void refreshHistory()
  }, [historyScope, refreshHistory])

  useEffect(() => {
    setHistoryBusy(false)
    setSelectedAssetId(null)
  }, [projectScope, hasProject])

  useEffect(() => {
    if (!selectedAssetId) return
    if (!history.some((item) => item.asset_id === selectedAssetId)) setSelectedAssetId(null)
  }, [history, selectedAssetId])

  useEffect(() => {
    const available = new Set(Object.keys(project?.assets ?? {}))
    setReferences((current) => {
      const next = current.filter((id) => available.has(id))
      return next.length === current.length ? current : next
    })
  }, [project])

  const finishGeneration = useCallback((res: AssetsGenerateJobResult, retry: RetryPlacement | null) => {
    const action = res.generated.reused ? 'Reused' : 'Generated'
    const id = res.generated.generation_id ? ` · ${res.generated.generation_id}` : ''
    if (res.placement?.state === 'failed') {
      const reason = res.placement.error?.message ?? 'the timeline target changed before placement'
      setErr(`The new asset ${res.asset_id} is ready, but it was not placed: ${reason}`)
      setRetryPlacement(retry)
      setNote(`${action} → ${res.asset_id}${id}. It was kept in Assets; Retry reuses it without another run.`)
    } else {
      setRetryPlacement(null)
      setNote(`${action} → ${res.asset_id}${id}${res.placement?.state === 'applied' ? ' · placed on timeline' : ''}. ${res.generated.cost_note}`)
    }
    onGenerated?.()
    void refreshHistory()
  }, [onGenerated, refreshHistory])
  const finishGenerationRef = useRef(finishGeneration)
  finishGenerationRef.current = finishGeneration

  const toggleReference = (assetId: string) => {
    setReferences((current) => {
      if (current.includes(assetId)) return current.filter((id) => id !== assetId)
      if (current.length >= 4) {
        setErr('You can use up to four references.')
        return current
      }
      setErr(null)
      return [...current, assetId]
    })
    disarm()
  }

  const prepareVariation = (record: GeneratedAssetRecord) => {
    if (!record.provider || !record.kind || !generationHistoryMatchesScope(historyOwnerScopeRef.current, projectScope)) return
    setProvider(record.provider)
    setKind(record.kind)
    setPrompt(record.prompt)
    setModel(record.model ?? '')
    setReferences(record.reference_asset_ids.filter((id) => project?.assets?.[id]).slice(0, 4))
    setVariation(`take-${Date.now().toString(36)}`)
    setArmed(false)
    setRetryPlacement(null)
    setErr(null)
    setNote('New variation ready. Check the inputs, then press Generate and confirm.')
  }

  const pollGeneration = useCallback((id: string, ownerKey: string, delayMs = 600) => {
    const request = generationRequestGuard.current.begin()
    const current = () => mountedRef.current && activeJobRef.current === id && generationRequestGuard.current.isCurrent(request)
    const poll = async () => {
      if (!current()) return
      let response
      try {
        response = await callVerb('jobs.status', { job_id: id })
      } catch {
        if (!current()) return
        setPhase('Waiting for server…')
        pollTimer.current = window.setTimeout(() => void poll(), 1200)
        return
      }
      if (!current()) return
      const job = response.ok ? response.result : undefined
      if (job?.state === 'done') {
        const retry = activeRetryRef.current
        activeJobRef.current = null
        activeRetryRef.current = null
        localStorage.removeItem(generationJobStorageKey(ownerKey))
        setJobId(null); setBusy(false); setPhase('')
        finishGenerationRef.current(job.result as AssetsGenerateJobResult, retry)
        return
      }
      if (job?.state === 'failed') {
        const retry = activeRetryRef.current
        activeJobRef.current = null
        activeRetryRef.current = null
        localStorage.removeItem(generationJobStorageKey(ownerKey))
        setJobId(null); setBusy(false); setPhase('')
        setRetryPlacement(retry)
        if (job.error?.code === 'job_cancelled') setErr('Generation cancelled.')
        else setErr(messageWithNextStep(job.error, 'The generation did not finish.'), job.error?.code ?? 'generation_failed')
        return
      }
      if (!response.ok) {
        const retry = activeRetryRef.current
        activeJobRef.current = null
        activeRetryRef.current = null
        localStorage.removeItem(generationJobStorageKey(ownerKey))
        setJobId(null); setBusy(false); setPhase('')
        setRetryPlacement(retry)
        setErr(messageWithNextStep(response.error, 'generation job was not found'), response.error?.code ?? 'failed')
        return
      }
      const pct = Math.round((job?.progress ?? 0) * 100)
      setPhase(job?.state === 'queued' ? 'Queued…' : `Generating… ${pct}%`)
      pollTimer.current = window.setTimeout(() => void poll(), 600)
    }
    pollTimer.current = window.setTimeout(() => void poll(), delayMs)
  }, [])

  useEffect(() => {
    if (pollTimer.current) window.clearTimeout(pollTimer.current)
    activeJobRef.current = null
    activeRetryRef.current = null
    setJobId(null); setBusy(false); setPhase('')
    setRetryPlacement(null); setErr(null); setNote(null); setArmed(false)
    if (!projectKey) return
    const active = readStoredGenerationJob(localStorage.getItem(generationJobStorageKey(projectKey)), projectKey)
    if (active) {
      activeJobRef.current = active.job_id
      activeRetryRef.current = active.retry_placement ?? null
      setJobId(active.job_id); setBusy(true); setPhase('Resuming…')
      pollGeneration(active.job_id, projectKey, 0)
    }
    return () => {
      if (pollTimer.current) window.clearTimeout(pollTimer.current)
    }
  }, [pollGeneration, projectKey, projectScope, jobStorageRevision])

  const requestedPlacement = (): VerbArgs['assets.generate']['placement'] => {
    if (retryPlacement) return retryPlacement
    if (placementMode === 'replace' && selectedReplaceReady && selectedMedia) {
      return { mode: 'replace', target_clip: selectedMedia.clipId }
    }
    if (placementMode === 'insert' && insertTrackReady) {
      return {
        mode: 'insert',
        track: insertTrack,
        at_ms: Math.max(0, Math.round(playheadMs)),
        duration_ms: Math.max(1, Math.round(insertDurationMs)),
      }
    }
    return undefined
  }

  // First click ARMS (shows the cost confirm); second click DISPATCHES. This is the
  // money gate — a real generation only fires on the explicit confirm.
  const onGenerateClick = async () => {
    if (!prompt.trim()) { setErr('Describe what to generate first.'); return }
    if (!project) { setErr('Open or create a project first.'); return }
    if (!retryPlacement && placementMode === 'insert' && !insertTrackReady) {
      setErr('Add or unlock a video track first.')
      return
    }
    if (!retryPlacement && placementMode === 'replace' && !selectedReplaceReady) {
      setErr('Select a video clip first.')
      return
    }
    if (!armed) { setErr(null); setNote(null); setArmed(true); return }

    const ownerKey = projectKey
    if (!ownerKey) return
    const request = generationRequestGuard.current.begin()
    setArmed(false)
    setBusy(true); setErr(null); setNote(null)
    try {
      // Only the schema-required + chosen args: prompt + provider + kind. model and
      // timeout_ms are left to the server default (the verb clamps timeout 10s–30m).
      const placement = requestedPlacement()
      const r = await callVerb('assets.generate', {
        prompt: prompt.trim(),
        expected_project_origin_sha256: project?.project_identity?.origin_path_sha256,
        provider,
        kind,
        model: model.trim() || undefined,
        references: references.length > 0 ? references : undefined,
        variation: variation ?? undefined,
        placement,
        rationale: `human: generate ${kind} via ${provider} CLI`,
      })
      const res: AssetsGenerateResult | undefined = r.ok ? r.result : undefined
      if (r.ok && res?.job_id) {
        const retry = retryFromPlacement(res.placement)
        // A response can arrive after B opens. Retain A's real job for its
        // original project, but do not display or poll it in B.
        localStorage.setItem(generationJobStorageKey(ownerKey), JSON.stringify({
          job_id: res.job_id,
          project_key: ownerKey,
          retry_placement: retry ?? undefined,
        } satisfies StoredGenerationJob))
        if (!mountedRef.current || !generationRequestGuard.current.isCurrent(request)) {
          window.dispatchEvent(new CustomEvent(GENERATION_JOB_STORED_EVENT, { detail: { projectKey: ownerKey } }))
          return
        }
        activeJobRef.current = res.job_id
        activeRetryRef.current = retry
        setRetryPlacement(null)
        setJobId(res.job_id); setPhase('Queued…')
        if (res.placement?.mode === 'insert') onGenerated?.()
        pollGeneration(res.job_id, ownerKey)
      } else {
        if (!mountedRef.current || !generationRequestGuard.current.isCurrent(request)) return
        setBusy(false)
        setErr(messageWithNextStep(r.error, 'generation failed'), r.error?.code ?? 'failed')
      }
    } catch {
      if (!mountedRef.current || !generationRequestGuard.current.isCurrent(request)) return
      setErr('Cut did not answer. Try again.')
      setBusy(false)
    }
  }

  const cancelGeneration = async () => {
    const active = activeJobRef.current
    const ownerKey = projectKey
    const ownerScope = projectScope
    if (!active || !ownerKey) return
    const retry = activeRetryRef.current
    setPhase('Canceling…')
    let response
    try {
      response = await callVerb('jobs.cancel', { job_id: active })
    } catch {
      if (!mountedRef.current || activeJobRef.current !== active || currentProjectScopeRef.current !== ownerScope) return
      setPhase('Waiting for server…')
      setErr('Cut did not answer. The generation is still running; try Cancel again.')
      return
    }
    // Polling may have observed the terminal cancellation while this response
    // was in flight. It already settled the same job and restored its retry
    // target; a late cancel response must not clear that state or a newer job.
    if (!mountedRef.current || activeJobRef.current !== active || currentProjectScopeRef.current !== ownerScope) return
    if (!response.ok) {
      setErr(messageWithNextStep(response.error, 'could not cancel generation'), response.error?.code ?? 'failed')
      return
    }
    activeJobRef.current = null
    activeRetryRef.current = null
    localStorage.removeItem(generationJobStorageKey(ownerKey))
    if (pollTimer.current) window.clearTimeout(pollTimer.current)
    setRetryPlacement(retry)
    setJobId(null); setBusy(false); setPhase('')
    setErr(retry
      ? 'Generation cancelled. The pending timeline slot was kept for retry.'
      : 'Generation cancelled.')
  }

  const prepareRetry = () => {
    if (!retryPlacement) return
    setErr(null)
    setNote(`Retry fills the pending slot in clip ${retryPlacement.target_clip}. Confirm to run it; an unchanged finished take is reused without a new charge.`)
    setArmed(true)
  }

  const placeExisting = async (record: GeneratedAssetRecord, mode: 'insert' | 'replace') => {
    if (!project || record.integrity !== 'verified' || !generationHistoryMatchesScope(historyOwnerScopeRef.current, projectScope)) return
    const ownerScope = projectScope
    setHistoryBusy(true); setErr(null); setNote(null); setSelectedAssetId(record.asset_id)
    try {
      const response = mode === 'insert'
        ? await callVerb('edit.insert', {
          asset: record.asset_id,
          expected_project_origin_sha256: project.project_identity?.origin_path_sha256,
          track: insertTrack,
          at_ms: Math.max(0, Math.round(playheadMs)),
          duration_ms: record.kind === 'image' ? Math.max(1, Math.round(insertDurationMs)) : undefined,
          rationale: `human: insert generated take ${record.generation_id}`,
        })
        : await callVerb('edit.replace', {
          target_clip: selectedMedia?.clipId ?? '',
          asset: record.asset_id,
          expected_project_origin_sha256: project.project_identity?.origin_path_sha256,
          fill_still_slot: record.kind === 'image' ? true : undefined,
          link_audio: false,
          rationale: `human: replace with generated take ${record.generation_id}`,
        })
      if (!mountedRef.current || currentProjectScopeRef.current !== ownerScope) return
      if (!response.ok) {
        setErr(messageWithNextStep(response.error, `The take was not ${mode === 'insert' ? 'inserted' : 'used as a replacement'}.`), response.error?.code ?? 'failed')
        return
      }
      setNote(`${mode === 'insert' ? 'Inserted' : 'Replaced with'} ${record.generation_id}.`)
      onGenerated?.()
    } catch {
      if (!mountedRef.current || currentProjectScopeRef.current !== ownerScope) return
      setErr('Cut did not answer. The take was not placed.')
    } finally {
      if (mountedRef.current && currentProjectScopeRef.current === ownerScope) setHistoryBusy(false)
    }
  }

  const replaceTrackLocked = selectedMedia?.locked === true
  const body = (
    <div className="gen-form" data-cut-generate-body>
      <AvailabilityGroup
        id="generate-media-project"
        conditions={{ 'project.none': !hasProject }}
        blocked="replace"
        renderEmpty={renderNoProject('rail')}
      >
        {/* provider */}
        <Select
          label="Generator (your own CLI)"
          data-cut-generate-provider
          value={provider}
          options={PROVIDERS.map((p) => ({ value: p.id, label: p.label }))}
          onChange={(value) => { setProvider(providerFromInput(value, provider)); disarm() }}
        />

        {/* kind (image | video) — constrained to what the generator supports */}
        <div className="gt-field">
          <span className="gt-field__label">Kind</span>
          <Segmented
            label="Kind"
            data-cut-generate-kind
            value={kind}
            onChange={(value) => { setKind(value === 'video' ? 'video' : 'image'); disarm() }}
            options={meta.kinds.map((k) => ({
              value: k,
              label: k.charAt(0).toUpperCase() + k.slice(1),
              icon: <Icon name={k === 'video' ? 'videoClip' : 'eye'} size={14} tone={k === 'video' ? 'media' : 'asset'} />,
              props: { 'data-cut-generate-kind-opt': k },
            }))}
          />
        </div>
        {!meta.kinds.includes('video') && (
          <p className="gt-note" data-cut-generate-provider-capability={provider}>
            This generator makes images only.
          </p>
        )}

        {/* prompt */}
        <TextArea prose
          label={`Describe the ${kind}`}
          data-cut-generate-prompt
          autoFocus
          rows={4}
          placeholder={kind === 'video'
            ? 'e.g. a slow drone shot over a misty pine forest at dawn'
            : 'e.g. a flat-design icon of a rocket on a navy background'}
          value={prompt}
          onChange={(e) => { setPrompt(e.target.value); disarm() }}
        />

        {/* PAID-GEN GUARD — always visible cost notice + a two-step confirm button. */}
        <Notice tone="warning" live="off" data-cut-generate-cost-notice>
          Uses your signed-in <b>{provider} CLI</b> and may consume provider credits.
        </Notice>
        <div className="gen-dock" data-cut-generate-dock>
          <RunControls
            provider={provider}
            kind={kind}
            armed={armed}
            busy={busy}
            phase={phase}
            jobId={jobId}
            descriptionEmpty={!prompt.trim()}
            placementMode={placementMode}
            retryTarget={retryPlacement?.target_clip ?? null}
            insertTrackReady={insertTrackReady}
            selectedMedia={selectedMedia}
            onGenerate={() => void onGenerateClick()}
            onCancelJob={() => void cancelGeneration()}
            onDisarm={() => setArmed(false)}
          />
        </div>

        <AvailabilityGroup
          id="generate-request-options"
          conditions={{ 'generate.busy-media': busy }}
          blocked="grey"
        >
          <RequestOptions
            project={project}
            references={references}
            onToggleReference={toggleReference}
            model={model}
            onModel={(value) => { setModel(value); disarm() }}
            variation={variation}
            onClearVariation={() => { setVariation(null); disarm() }}
            placementMode={placementMode}
            onPlacementMode={(mode) => { setPlacementMode(mode); disarm() }}
            videoTracks={videoTracks.map((track) => ({ id: track.id, locked: track.locked === true }))}
            insertTrack={insertTrack}
            onInsertTrack={(id) => { setInsertTrack(id); disarm() }}
            insertDurationMs={insertDurationMs}
            onInsertDurationMs={(ms) => { setInsertDurationMs(ms); disarm() }}
            playheadMs={playheadMs}
            selectedMedia={selectedMedia}
            insertTrackReady={insertTrackReady}
            retryTarget={retryPlacement?.target_clip ?? null}
          />
        </AvailabilityGroup>


        {busy && phase && <p className="gt-note" data-cut-generate-job-state>{phase}</p>}

        {err && <Notice tone="error" live="assertive" data-cut-generate-error data-cut-error-code={errCode ?? undefined}>{err}</Notice>}
        {retryPlacement && !busy && !armed && (
          <div className="gen-retry" data-cut-generate-retry={retryPlacement.target_clip}>
            <span>The pending timeline slot is still available.</span>
            <Button variant="quiet" size="sm" data-cut-generate-retry-prepare icon={<Icon name="reset" size={14} />} onClick={prepareRetry}>
              Prepare retry
            </Button>
          </div>
        )}
        {note && <p className="gt-note" data-cut-generate-note>{note}</p>}

        <p className="gt-note">
          Generated files are checked, then added to Assets.
        </p>

        <GenerationHistory
          key={projectScope}
          items={generationHistoryMatchesScope(historyOwnerScopeRef.current, projectScope) ? history : []}
          loading={historyLoading}
          selectedReferences={references}
          selectedAssetId={selectedAssetId}
          placing={historyBusy}
          insertBlocked={!insertTrackReady}
          replaceNoVideo={!selectedMedia}
          replaceLocked={replaceTrackLocked}
          onToggleReference={(id) => {
            if (generationHistoryMatchesScope(historyOwnerScopeRef.current, projectScope)) toggleReference(id)
          }}
          onPrepareVariation={prepareVariation}
          onSelectTake={(record) => {
            if (!generationHistoryMatchesScope(historyOwnerScopeRef.current, projectScope)) return
            setSelectedAssetId(record ? record.asset_id : null)
            setErr(null)
          }}
          onInsert={(record) => void placeExisting(record, 'insert')}
          onReplace={(record) => void placeExisting(record, 'replace')}
        />
      </AvailabilityGroup>
    </div>
  )

  return (
    <section className="gen-embed" data-cut-generate data-cut-generate-open="true" data-cut-generate-embed aria-label="Generate (AI)">
      {body}
    </section>
  )
}
