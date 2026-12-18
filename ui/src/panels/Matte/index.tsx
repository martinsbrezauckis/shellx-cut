// panels/Matte — the AI background-removal drawer for edit.matte.
// Role: a right-side drawer (the Grade/Title drawer family) that drives ONE verb
// — edit.matte — to cut a subject out of the SELECTED media clip WITHOUT a green
// screen, plus the SEAMLESS requirements path (system.setup_matte) when the local
// matte runtime is absent.
//
// UX LOCKED: an in-app sidebar/tab — NEVER a second window. When the
// runtime is missing the drawer shows ONE sentence + the install step (Background
// Removal ~14 MB, or the Premium tier with a separate-licence note), gated off the
// doctor `matte` / `matte_premium` cards. When ready it shows the manual controls
// (model · mode · quality · replace-bg · premium subject seed) — usable WITHOUT an agent.
// The preview composite already works through the render pipeline, so applying a matte
// flips the Preview to COMPOSED and the cutout shows at the playhead.
//
// Greying: ONE state at a time at the top (group `matte-state`: checking, could not
// check, not installed, no video clip); a clip on a locked track greys the controls (group
// `matte-edit`); an install in progress greys the model choice and the Premium offer (group
// `matte-installing`). Opened with no usable clip the drawer is docked (the timeline stays usable
// so a clip can be chosen); opened with a clip it is modal as before.
//
// TRUST STORY: no live preview in the drawer. Fires the verb; the Preview poster
// shows the actually-matted frame. Receipt = the verb result. Relay-drivable:
// ui.open{panel:"matte"} opens it; the drawer is visible in ui.state.
//
// Callers: App.tsx (mounted when open, with the selected clip id + playhead).
// Deps: lib/client (verbs), ds/ (shared components).

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Button, Checkbox, Segmented } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { ColorField, NumberField, PositionPad } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { callVerb, type Project } from '../../lib/client'
import { matteSubjectSeed, matteResultFromReceipt, matteFailureText, matteSetupStillRunningText, type MatteResult } from './contract'
import { matteDoctorFailureText, useMatteDoctor } from './useMatteDoctor'
import { matteToolReady } from './matteState'
import { premiumMatteAvailability } from '../../lib/doctor'
import { PremiumTierPanel } from './PremiumTierPanel'
import { ToolLicencePointer } from '../../components/ToolLicencePointer'
import { emptyFor } from '../toolpanel/emptyFor'
import { findVideoClip, NO_ANSWER, unlockTrack } from '../toolpanel/toolText'
import '../toolpanel/toolpanel.css'
import './matte.css'

export interface MatteDrawerProps {
  project: Project | null
  /** The clip to matte (App passes selectedClipIds[0]). */
  clipId: string | null
  /** Current playhead (ms) — the default frame for the premium subject seed. */
  playheadMs: number
  onClose: () => void
}

type Tier = 'rvm' | 'matanyone'
type MatteMode = 'remove' | 'replace'
type MatteQuality = 'fast' | 'good'

/** The choices of the form. They live in the drawer, not in the controls: a re-check of the tool replaces the controls with
 *  the checking sentence for a moment, and the person's choices (and an open Premium offer) must survive that. */
interface MatteForm {
  model: Tier; setModel: (tier: Tier) => void
  mode: MatteMode; setMode: (mode: MatteMode) => void
  quality: MatteQuality; setQuality: (quality: MatteQuality) => void
  bgColor: string; setBgColor: (color: string) => void
  usePick: boolean; setUsePick: (on: boolean) => void
  pickX: number; setPickX: (x: number) => void
  pickY: number; setPickY: (y: number) => void
  showPremiumConsent: boolean; setShowPremiumConsent: (on: boolean) => void
}

interface ControlsProps {
  form: MatteForm
  project: Project | null
  clipId: string | null
  playheadMs: number
  probeState: 'probing' | 'error' | 'absent' | 'ready'
  premiumReady: boolean
  premiumCard: ReturnType<typeof useMatteDoctor>['premiumCard']
  installing: string | null
  err: string | null
  setErr: (e: string | null) => void
  install: (tier: Tier) => Promise<void>
  probe: (refresh?: boolean) => Promise<void>
}

export default function MatteDrawer({ project, clipId, playheadMs, onClose }: MatteDrawerProps) {
  const projectOrigin = project?.project_identity?.origin_path_sha256 ?? null
  const { probeState, premiumReady, premiumCard, docHint, probeError, probe, currentScope } = useMatteDoctor(projectOrigin)
  const place = useMemo(() => findVideoClip(project, clipId), [project, clipId])
  // Docked (no scrim, the timeline stays usable) when opened without a usable clip, so a clip can be chosen
  // while the drawer is open; modal as before when opened with one. Decided at open, never flipped later.
  const [docked] = useState(() => !place.found)

  // The runtime is usable when either tier is installed. Premium is a complete
  // matte path, not merely an add-on to the base RVM card.
  const ready = matteToolReady(probeState, premiumReady)

  const [model, setModel] = useState<Tier>('rvm')
  const [mode, setMode] = useState<MatteMode>('remove')
  const [quality, setQuality] = useState<MatteQuality>('good')
  const [bgColor, setBgColor] = useState('#00B140') // a green for replace
  const [usePick, setUsePick] = useState(false) // premium: subject point
  const [pickX, setPickX] = useState(0.5)
  const [pickY, setPickY] = useState(0.5)
  const [showPremiumConsent, setShowPremiumConsent] = useState(false)
  const form: MatteForm = { model, setModel, mode, setMode, quality, setQuality, bgColor, setBgColor, usePick, setUsePick, pickX, setPickX, pickY, setPickY, showPremiumConsent, setShowPremiumConsent }

  const [installing, setInstalling] = useState<string | null>(null)
  const [err, setErr] = useState<string | null>(null)
  const installScopeEpoch = useRef(0)
  const pollSetupJob = useCallback(async (jobId: string, current: () => boolean) => {
    for (let i = 0; ; i += 1) {
      if (i === 720 && current()) setErr(matteSetupStillRunningText(jobId))
      if (!current()) return false
      let r
      const statusController = new AbortController()
      const statusDeadline = window.setTimeout(() => statusController.abort(), 15000)
      try {
        r = await callVerb('jobs.status', { job_id: jobId }, statusController.signal)
      } catch {
        if (current()) setErr(`Could not check background removal setup. It may still be running (job ${jobId}); check the Jobs list before starting another.`)
        await new Promise((resolve) => window.setTimeout(resolve, 1000))
        continue
      } finally {
        window.clearTimeout(statusDeadline)
      }
      if (!current()) return false
      if (!r.ok) {
        if (r.error?.code === 'not_found') {
          setErr('This setup is no longer running. Check again, and start it again if it is still needed.')
          return true
        }
        setErr(`${matteFailureText(r.error, 'installation')} The setup may still be running (job ${jobId}); check the Jobs list before starting another.`)
        await new Promise((resolve) => window.setTimeout(resolve, 1000))
        continue
      }
      const job = r.result as { state?: string; error?: { message?: string; suggested_action?: string }; message?: string } | undefined
      if (job?.state === 'done') { setErr(null); return true }
      if (job?.state === 'failed') {
        setErr(matteFailureText(job.error, 'job'))
        return false
      }
      await new Promise((resolve) => window.setTimeout(resolve, 1000))
    }
  }, [])

  // A drawer can be closed while its setup continues, or opened after setup
  // started in Settings. Reattach to that job before offering another install.
  useEffect(() => {
    installScopeEpoch.current += 1
    const epoch = installScopeEpoch.current
    const current = () => installScopeEpoch.current === epoch && currentScope(projectOrigin)
    const controller = new AbortController()
    const deadline = window.setTimeout(() => controller.abort(), 15000)
    setInstalling('checking')
    setErr(null)
    void (async () => {
      try {
        const reply = await callVerb('jobs.list', {}, controller.signal)
        window.clearTimeout(deadline)
        if (!current()) return
        if (!reply.ok) {
          setErr(`${matteDoctorFailureText(reply.error)} A setup may still be running; check the Jobs list.`)
          return
        }
        const jobs = (reply.result as { jobs?: { job_id: string; kind: string; state: string }[] } | undefined)?.jobs ?? []
        const active = jobs.find((job) => job.kind === 'setup_matte' && (job.state === 'queued' || job.state === 'running'))
        if (!active) return
        setInstalling('background')
        setErr(matteSetupStillRunningText(active.job_id))
        if (await pollSetupJob(active.job_id, current)) {
          if (current()) await probe(true)
        }
      } catch {
        window.clearTimeout(deadline)
        if (current()) setErr('Could not check setup jobs. A setup may still be running; check the Jobs list.')
      } finally {
        if (current()) setInstalling(null)
      }
    })()
    return () => { installScopeEpoch.current += 1; window.clearTimeout(deadline); controller.abort() }
  }, [projectOrigin, currentScope, pollSetupJob, probe])

  // Install the base (RVM) or premium (MatAnyone2) runtime via system.setup_matte.
  const install = async (tier: Tier) => {
    const installOrigin = projectOrigin
    const installEpoch = installScopeEpoch.current
    const current = () => installScopeEpoch.current === installEpoch && currentScope(installOrigin)
    setInstalling(tier)
    setErr(null)
    try {
      const args = tier === 'matanyone'
        ? { model: 'matanyone' as const }
        : { model: 'rvm' as const }
      const r = await callVerb('system.setup_matte', args)
      if (!current()) return
      if (!r.ok) {
        setErr(matteFailureText(r.error, 'installation'))
        return
      }
      const jobId = (r.result as { job_id?: string } | undefined)?.job_id
      if (jobId) {
        const ok = await pollSetupJob(jobId, current)
        if (!ok) return
      }
      // Re-probe so the card flips ready when the model lands.
      if (current()) await probe(true)
    } catch {
      if (current()) setErr(NO_ANSWER)
    } finally {
      if (current()) setInstalling(null)
    }
  }

  const premiumAvailability = premiumMatteAvailability(premiumCard)
  // ONE state at a time; the first that holds is the sentence (written order = priority: setup first, then the clip).
  const stateConditions = {
    'drawers.matte-checking': probeState === 'probing',
    'drawers.matte-check-failed': probeState === 'error',
    'drawers.matte-not-installed': probeState === 'absent' && !ready,
    'selection.no-video-clip': ready && !place.found,
  }

  return (
    <Drawer
      title="Background removal"
      description="Standard is designed for people. For animals or objects, try Premium’s subject picker if available."
      modal={!docked}
      data-cut-matte=""
      data-cut-matte-open="true"
      data-cut-matte-ready={ready ? 'true' : 'false'}
      scrimProps={{ 'data-cut-matte-scrim': '' }}
      closeProps={{ 'data-cut-matte-close': '' }}
      onClose={onClose}
    >
      <div className="tp-stack">
        {/* ONE state at a time: checking, could not check, not installed, no video clip; else the controls. */}
        <AvailabilityGroup id="matte-state" conditions={stateConditions} blocked="replace" renderEmpty={emptyFor(undefined, (answer) => (answer.rule === 'drawers.matte-check-failed' ? 'error' : answer.rule === 'drawers.matte-not-installed' ? 'no-content' : 'no-selection'))}>
          <AvailabilityGroup
            id="matte-edit"
            conditions={{ 'track.locked': place.locked }}
            blocked="grey"
            onNext={() => void unlockTrack(place.trackId)}
          >
            <MatteControls
              key={clipId ?? 'none'}
              form={form}
              project={project}
              clipId={clipId}
              playheadMs={playheadMs}
              probeState={probeState}
              premiumReady={premiumReady}
              premiumCard={premiumCard}
              installing={installing}
              err={err}
              setErr={setErr}
              install={install}
              probe={probe}
            />
          </AvailabilityGroup>
        </AvailabilityGroup>

        {probeState === 'error' && (
          <div className="tp-stack" data-cut-matte-probe-error="">
            <Button data-cut-action="matte-recheck" data-cut-matte-recheck onClick={() => { void probe(true) }}>
              Check again
            </Button>
            {(probeError || err) && <Notice tone="error" live="assertive"><span data-cut-matte-error="">{probeError || err}</span></Notice>}
          </div>
        )}

        {probeState === 'absent' && !ready && (
          <AvailabilityGroup id="matte-installing" conditions={{ 'drawers.matte-installing': installing !== null }} blocked="grey">
            <SetupCard
              docHint={docHint}
              premiumAvailability={premiumAvailability}
              premiumCard={premiumCard}
              installing={installing}
              err={err}
              install={install}
              probe={probe}
            />
          </AvailabilityGroup>
        )}
      </div>
    </Drawer>
  )
}

/** The setup place: the install step of the base tool, the Premium offer, Check again. */
function SetupCard({ docHint, premiumAvailability, premiumCard, installing, err, install, probe }: {
  docHint: string | null
  premiumAvailability: ReturnType<typeof premiumMatteAvailability>
  premiumCard: ControlsProps['premiumCard']
  installing: string | null
  err: string | null
  install: ControlsProps['install']
  probe: ControlsProps['probe']
}) {
  const shared = useControl('matte-setup-controls')
  const greyed = shared.state === 'ready' ? undefined : shared
  return (
    <div className="tp-stack" data-cut-matte-requirements="">
      <p className="tp-note">{docHint ?? 'AI background removal needs a small on-device model.'}</p>
      <Button
        variant="primary"
        block
        data-cut-action="matte-install-rvm"
        data-cut-matte-install-rvm
        availability={greyed}
        busy={installing === 'rvm'}
        onClick={() => void install('rvm')}
      >
        {installing === 'rvm' ? 'Installing…' : 'Install Standard (~14 MB)'}
      </Button>
      <ToolLicencePointer kind="rvm" className="tp-note" />
      <PremiumTierPanel
        availability={premiumAvailability}
        hint={premiumCard?.hint ?? null}
        setupBlocked={premiumCard?.details?.setup_supported === false}
        installing={installing}
        error={err}
        context="requirements"
        onInstall={() => void install('matanyone')}
        onRecheck={() => void probe(true)}
      />
      <Button variant="quiet" data-cut-action="matte-recheck" data-cut-matte-recheck availability={greyed} onClick={() => void probe(true)}>
        Check again
      </Button>
      {err && <Notice tone="error" live="assertive"><span data-cut-matte-error="">{err}</span></Notice>}
    </div>
  )
}

/** The controls: the tool is ready and a video clip is selected. */
function MatteControls({ form, project, clipId, playheadMs, probeState, premiumReady, premiumCard, installing, err, setErr, install, probe }: ControlsProps) {
  const shared = useControl('matte-controls')
  const greyed = shared.state === 'ready' ? undefined : shared
  const premiumAvailability = premiumMatteAvailability(premiumCard)
  const { model, setModel, mode, setMode, quality, setQuality, bgColor, setBgColor, usePick, setUsePick, pickX, setPickX, pickY, setPickY, showPremiumConsent, setShowPremiumConsent } = form

  const [busy, setBusy] = useState<'apply' | 'clear' | null>(null)
  const [result, setResult] = useState<MatteResult | null>(null)

  useEffect(() => {
    if (premiumReady && probeState !== 'ready') setModel('matanyone')
    else if (!premiumReady && probeState === 'ready' && model === 'matanyone') {
      setModel('rvm')
      setShowPremiumConsent(true)
    }
  }, [premiumReady, probeState, model])

  // A new Doctor response can make a previously selected tier unavailable before
  // the state-sync effect runs. Never submit that stale Premium choice.
  const effectiveModel: Tier = model === 'matanyone' && !premiumReady ? 'rvm' : model

  // Fire edit.matte for the selected clip.
  const apply = async (enabled: boolean) => {
    if (!clipId || busy) return
    setBusy(enabled ? 'apply' : 'clear')
    setErr(null)
    setResult(null)
    try {
      const args: Record<string, unknown> = { clip: clipId, model: effectiveModel, quality, enabled }
      if (enabled) {
        args.mode = mode
        if (mode === 'replace') args.bg = { type: 'color', color: bgColor }
        if (effectiveModel === 'matanyone' && usePick) {
          args.seed = matteSubjectSeed(project, clipId, playheadMs, pickX, pickY)
        }
      }
      const r = await callVerb('edit.matte', args as never)
      if (r.ok) {
        setResult(matteResultFromReceipt(r.result, clipId, enabled))
        document.dispatchEvent(new CustomEvent('cut:show-composed'))
      } else {
        setErr(matteFailureText(r.error, 'background removal'))
      }
    } catch (error) {
      setErr(error instanceof Error ? error.message : 'Background removal could not be applied.')
    } finally {
      setBusy(null)
    }
  }

  // Apply and Restore are two edits of one clip: while one runs the other waits (a bake can take a while).
  const applyAnswer = useControl('matte-apply', { 'operation.running': busy === 'clear' })
  const clearAnswer = useControl('matte-remove', { 'operation.running': busy === 'apply' })
  const premiumSuffix = premiumReady ? ''
    : premiumAvailability === 'missing' ? ' (install)'
      : premiumAvailability === 'hardware-unavailable' ? (premiumCard?.details?.setup_supported === false ? ' (not supported)' : ' (needs NVIDIA)')
        : ' (check)'

  return (
    <>
      {/* model + the Premium offer: greyed together while a tier installs */}
      <AvailabilityGroup id="matte-installing" conditions={{ 'drawers.matte-installing': installing !== null }} blocked="grey">
        <ModelChoice
          effectiveModel={effectiveModel}
          premiumReady={premiumReady}
          premiumSuffix={premiumSuffix}
          onChoose={(tier) => { if (tier === 'matanyone' && !premiumReady) setShowPremiumConsent(true); else setModel(tier) }}
          showPanel={!premiumReady && (showPremiumConsent || model === 'matanyone')}
          premiumAvailability={premiumAvailability}
          premiumCard={premiumCard}
          installing={installing}
          err={err}
          install={install}
          probe={probe}
          outerGreyed={greyed}
        />
      </AvailabilityGroup>

      {/* mode */}
      <Segmented
        label="Mode"
        value={mode}
        onChange={(v) => setMode(v === 'replace' ? 'replace' : 'remove')}
        data-cut-matte-mode=""
        options={[
          { value: 'remove', label: 'Remove', availability: greyed, props: { 'data-cut-matte-mode-remove': '' } },
          { value: 'replace', label: 'Replace', availability: greyed, props: { 'data-cut-matte-mode-replace': '' } },
        ]}
      />
      <p className="tp-note">{mode === 'remove' ? 'The video layer below shows through.' : 'The background becomes one color.'}</p>

      {mode === 'replace' && (
        <ColorField label="Background color" swatchLabel="Background color" data-cut-matte-bg value={bgColor} availability={greyed} onChange={setBgColor} />
      )}

      {/* quality */}
      <Segmented
        label="Quality"
        value={quality}
        onChange={(v) => setQuality(v === 'fast' ? 'fast' : 'good')}
        data-cut-matte-quality=""
        options={[
          { value: 'fast', label: 'Fast', availability: greyed, props: { 'data-cut-matte-quality-fast': '' } },
          { value: 'good', label: 'Good', availability: greyed, props: { 'data-cut-matte-quality-good': '' } },
        ]}
      />

      {/* premium subject seed (click-to-pick, manual point) */}
      {effectiveModel === 'matanyone' && (
        <div className="tp-stack">
          <Checkbox
            label="Choose which person or object to keep"
            data-cut-matte-pick
            checked={usePick}
            availability={greyed}
            onChange={(e) => setUsePick(e.target.checked)}
          />
          {usePick && (
            <div className="mt-pick" data-cut-matte-pick-xy="">
              <PositionPad
                label="Subject point"
                data-cut-matte-pick-pad
                anchors={false}
                x={pickX}
                y={pickY}
                availability={greyed}
                onChange={(x, y) => { setPickX(x); setPickY(y) }}
              />
              <div className="mt-pick__fields">
                <NumberField label="Across (0 to 1)" data-cut-matte-pick-x min={0} max={1} step={0.01} value={pickX} availability={greyed} onPreview={setPickX} onCommit={setPickX} />
                <NumberField label="Down (0 to 1)" data-cut-matte-pick-y min={0} max={1} step={0.01} value={pickY} availability={greyed} onPreview={setPickY} onCommit={setPickY} />
              </div>
            </div>
          )}
          <p className="tp-note">The point is taken at the playhead.</p>
        </div>
      )}

      <Button
        variant="primary"
        block
        data-cut-action="matte-apply"
        data-cut-matte-apply
        availability={greyed ?? applyAnswer}
        busy={busy === 'apply'}
        onClick={() => void apply(true)}
      >
        {busy === 'apply' ? 'Removing…' : 'Apply background removal'}
      </Button>
      <Button
        data-cut-action="matte-remove"
        data-cut-matte-remove
        block
        availability={greyed ?? clearAnswer}
        busy={busy === 'clear'}
        onClick={() => void apply(false)}
      >
        {busy === 'clear' ? 'Restoring…' : 'Restore the clip'}
      </Button>

      {err && <Notice tone="error" live="assertive"><span data-cut-matte-error="">{err}</span></Notice>}
      {result && (
        <Notice tone="success">
          <span data-cut-matte-result="">
            <span data-cut-matte-result-state={result.enabled === false ? 'cleared' : 'applied'}>
              {result.enabled === false ? 'Clip restored.' : 'Background removed.'}
            </span>{' '}
            Scrub to the clip to see the cutout in the composed preview.
          </span>
        </Notice>
      )}
    </>
  )
}

/** Standard / Premium, and the Premium offer when Premium is chosen and not ready. */
function ModelChoice({ effectiveModel, premiumReady, premiumSuffix, onChoose, showPanel, premiumAvailability, premiumCard, installing, err, install, probe, outerGreyed }: {
  effectiveModel: Tier
  premiumReady: boolean
  premiumSuffix: string
  onChoose: (tier: Tier) => void
  showPanel: boolean
  premiumAvailability: ReturnType<typeof premiumMatteAvailability>
  premiumCard: ControlsProps['premiumCard']
  installing: string | null
  err: string | null
  install: ControlsProps['install']
  probe: ControlsProps['probe']
  outerGreyed: ReturnType<typeof useControl> | undefined
}) {
  const shared = useControl('matte-model-controls')
  const greyed = shared.state === 'ready' ? outerGreyed : shared
  return (
    <>
      <Segmented
        label="Model"
        value={effectiveModel}
        onChange={(v) => onChoose(v === 'matanyone' ? 'matanyone' : 'rvm')}
        data-cut-matte-model=""
        options={[
          { value: 'rvm', label: 'Standard (people)', availability: greyed, props: { 'data-cut-matte-model-rvm': '' } },
          {
            value: 'matanyone',
            label: `Premium${premiumSuffix}`,
            availability: greyed,
            tooltip: premiumReady ? 'Cleaner edges and subject picking' : 'Check Premium availability',
            props: { 'data-cut-matte-model-premium': '' },
          },
        ]}
      />
      {showPanel && (
        <PremiumTierPanel
          availability={premiumAvailability}
          hint={premiumCard?.hint ?? null}
          setupBlocked={premiumCard?.details?.setup_supported === false}
          installing={installing}
          error={err}
          context="controls"
          onInstall={() => void install('matanyone')}
          onRecheck={() => void probe(true)}
        />
      )}
    </>
  )
}
