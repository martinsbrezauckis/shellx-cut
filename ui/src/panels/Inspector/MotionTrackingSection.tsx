import { useCallback, useEffect, useMemo, useState } from 'react'
import {
  callVerb,
  type MotionClipLink,
  type MotionTrackingInventory,
} from '../../lib/client'
import { AvailabilityGroup, useControl, useOwnControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Loading } from '../../ds/feedback'
import { NumberField, Select, TextField } from '../../ds/inputs'
import { failureText } from './inspectorFeedback'
import {
  defaultTrackingAnalysisId,
  normalizedTrackingRegion,
  trackingModelForMode,
  trackingVerificationLabel,
  type MotionTrackingMode,
  type MotionTrackingRegionPercent,
} from './motionTrackingModel'

export interface MotionTrackingSectionProps {
  link: MotionClipLink
}

type BusyAction = 'load' | 'analyze' | 'inspect' | 'apply' | 'verify' | 'detach'

const DEFAULT_REGION: MotionTrackingRegionPercent = { x: 25, y: 25, width: 50, height: 50 }

export default function MotionTrackingSection({ link }: MotionTrackingSectionProps) {
  const [inventory, setInventory] = useState<MotionTrackingInventory | null>(null)
  const [analysisId, setAnalysisId] = useState(link.tracking?.analysisId || defaultTrackingAnalysisId(link.clipId))
  const [assetId, setAssetId] = useState(link.tracking?.assetId || '')
  const [layerId, setLayerId] = useState(link.tracking?.attachedLayerId || '')
  const [mode, setMode] = useState<MotionTrackingMode>(link.tracking?.mode || 'point')
  const [region, setRegion] = useState(DEFAULT_REGION)
  const [everyMs, setEveryMs] = useState(100)
  const [busy, setBusy] = useState<BusyAction | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const [loadFailed, setLoadFailed] = useState(false)

  const loadInventory = useCallback(async (preserveNote = false) => {
    if (!link.sourcePath) return
    setBusy((current) => current ?? 'load')
    try {
      const response = await callVerb('motion.link.tracking.inventory', { clip: link.clipId })
      if (!response.ok || !response.result) {
        setLoadFailed(true)
        return
      }
      setInventory(response.result.inventory)
      setLoadFailed(false)
      setAssetId((current) => current || response.result!.inventory.videoAssets.find((asset) => asset.available)?.id || '')
      setLayerId((current) => current || response.result!.inventory.targetLayers[0]?.id || '')
      if (!preserveNote) setNote(null)
    } catch (error) {
      setLoadFailed(true)
    } finally {
      setBusy((current) => current === 'load' ? null : current)
    }
  }, [link.clipId, link.sourcePath])

  useEffect(() => { void loadInventory(false) }, [loadInventory, link.sourceRevision])

  const normalizedRegion = useMemo(() => normalizedTrackingRegion(region), [region])
  const canAnalyze = !!inventory && !!assetId && !!analysisId && !!normalizedRegion && busy === null
  const canUseAnalysis = !!inventory && !!analysisId && !!layerId && busy === null
  const attachedLayerId = link.tracking?.attachedLayerId || inventory?.targetLayers.find((layer) => layer.trackingAttached)?.id || null

  const analyze = async () => {
    if (!normalizedRegion) { setNote('Keep the region inside the frame (0 to 100 %).'); return }
    if (!canAnalyze) return
    setBusy('analyze')
    setNote('Analyzing the footage…')
    try {
      const response = await callVerb('motion.link.tracking.request', {
        clip: link.clipId,
        analysis_id: analysisId,
        asset_id: assetId,
        mode,
        model: trackingModelForMode(mode),
        region: normalizedRegion,
        every_ms: everyMs,
        rationale: 'inspector: analyze linked Motion footage',
      })
      setNote(response.ok ? 'The analysis is done.' : failureText(response, 'The analysis could not be run. Try again.'))
      if (response.ok) await loadInventory(true)
    } catch (error) {
      setNote('The analysis could not be run. Try again.')
    } finally {
      setBusy(null)
    }
  }

  const inspect = async () => {
    if (!analysisId || busy) return
    setBusy('inspect')
    setNote('Checking the source…')
    try {
      const response = await callVerb('motion.link.tracking.inspect', { clip: link.clipId, analysis_id: analysisId })
      setNote(response.ok
        ? response.result?.current ? 'The analysis and the source are current.' : 'The source changed. Analyze the footage again.'
        : failureText(response, 'The check could not be run. Try again.'))
    } catch (error) {
      setNote('The check could not be run. Try again.')
    } finally {
      setBusy(null)
    }
  }

  const apply = async () => {
    if (!canUseAnalysis) return
    setBusy('apply')
    setNote('Applying the stabilization…')
    try {
      const response = await callVerb('motion.link.tracking.apply', {
        clip: link.clipId,
        analysis_id: analysisId,
        layer_id: layerId,
        rationale: 'inspector: apply linked Motion stabilization',
      })
      setNote(response.ok
        ? `Stabilization applied${response.result?.plan.fidelity ? ` (${response.result.plan.fidelity})` : ''}. Refresh the render to update the picture.`
        : failureText(response, 'The stabilization could not be applied. Try again.'))
      if (response.ok) await loadInventory(true)
    } catch (error) {
      setNote('The stabilization could not be applied. Try again.')
    } finally {
      setBusy(null)
    }
  }

  const verify = async () => {
    const target = attachedLayerId || layerId
    if (!target || busy) return
    setBusy('verify')
    setNote('Verifying…')
    try {
      const response = await callVerb('motion.link.tracking.verify', {
        clip: link.clipId,
        layer_id: target,
        ...(analysisId ? { analysis_id: analysisId } : {}),
      })
      setNote(response.ok && response.result
        ? trackingVerificationLabel(response.result.verification)
        : failureText(response, 'The check could not be run. Try again.'))
    } catch (error) {
      setNote('The check could not be run. Try again.')
    } finally {
      setBusy(null)
    }
  }

  const detach = async () => {
    const target = attachedLayerId || layerId
    if (!target || busy) return
    setBusy('detach')
    setNote('Restoring the earlier keyframes…')
    try {
      const response = await callVerb('motion.link.tracking.detach', {
        clip: link.clipId,
        layer_id: target,
        rationale: 'inspector: detach linked Motion stabilization',
      })
      setNote(response.ok ? 'Stabilization removed. Refresh the render to update the picture.' : failureText(response, 'The stabilization could not be removed. Try again.'))
      if (response.ok) await loadInventory(true)
    } catch (error) {
      setNote('The stabilization could not be removed. Try again.')
    } finally {
      setBusy(null)
    }
  }

  const setRegionField = (field: keyof MotionTrackingRegionPercent, value: number) => {
    setRegion((current) => ({ ...current, [field]: value }))
  }

  const running = busy !== null && busy !== 'load'
  const analysisKnown = !!inventory?.analyses.some((analysis) => analysis.analysisId === analysisId)
  const hasFootage = !!inventory?.videoAssets.some((asset) => asset.available)
  const hasLayer = (inventory?.targetLayers.length ?? 0) > 0
  // Edits of the linked source take the track-locked group's answer; Inspect and Verify only read,
  // so they use useOwnControl (not the group answer) and stay active on a locked track.
  const analyzeAnswer = useControl('motion-tracking-analyze', { 'operation.running': running && busy !== 'analyze', 'field.required-missing': !analysisId })
  const applyAnswer = useControl('motion-tracking-apply', {
    'operation.running': running && busy !== 'apply',
    'field.required-missing': !analysisId,
    'inspector.tracking-no-analysis': !analysisKnown,
    'inspector.tracking-no-layer': !hasLayer,
  })
  const pickAnswer = useControl('motion-tracking-pick')
  const detachAnswer = useControl('motion-tracking-detach', { 'operation.running': running && busy !== 'detach', 'inspector.tracking-not-attached': !attachedLayerId })
  const inspectAnswer = useOwnControl('motion-tracking-inspect', { 'operation.running': running && busy !== 'inspect', 'field.required-missing': !analysisId, 'inspector.tracking-no-analysis': !analysisKnown })
  const verifyAnswer = useOwnControl('motion-tracking-verify', { 'operation.running': running && busy !== 'verify', 'inspector.tracking-not-attached': !attachedLayerId })

  // Without an editable source the line over the Motion actions says what to do: nothing is drawn here.
  if (!link.sourcePath) return null

  return (
    <div className="insp__motion-tracking" data-cut-motion-tracking data-cut-motion-tracking-state={link.tracking?.lifecycleState || 'idle'}>
      <div className="insp__subhead">Track & stabilize</div>
      <p className="insp__hint">Track a subject in the package footage, then apply it as a stabilization. Your render stays as it is until you refresh it.</p>
      {!inventory && !loadFailed && <Loading label="Reading the tracking controls…" size="sm" />}
      {!inventory && loadFailed && (
        <div className="insp__row">
          <p className="insp__hint">The tracking controls could not be read.</p>
          <Button data-cut-action="motion-tracking-reload" size="sm" onClick={() => { setLoadFailed(false); void loadInventory(false) }}>Try again</Button>
        </div>
      )}
      {inventory && (
        <AvailabilityGroup id="motion-tracking-form" conditions={{ 'inspector.tracking-no-footage': !hasFootage }} blocked="replace" reasonClassName="insp__hint">
          <div className="insp__motion-grid">
            <TextField data-cut-motion-tracking-analysis label="Analysis" size="sm" value={analysisId} list={`tracking-analyses-${link.clipId}`} onChange={(event) => setAnalysisId(event.currentTarget.value)} />
            <datalist id={`tracking-analyses-${link.clipId}`}>{inventory.analyses.map((analysis) => <option key={analysis.analysisId} value={analysis.analysisId}>{analysis.state}</option>)}</datalist>
            <Select label="Footage" data-cut-motion-tracking-asset value={assetId || null} availability={pickAnswer}
  options={inventory.videoAssets.map((asset) => ({ value: asset.id, label: `${asset.name}${asset.available ? '' : ' (missing)'}`, availability: asset.available ? undefined : { state: 'not-now', rule: 'source.offline', reason: 'Relink this source first.' } }))}
  onChange={(value) => setAssetId(value)} />
            <Select label="Target" data-cut-motion-tracking-layer value={layerId || null} availability={pickAnswer}
  options={inventory.targetLayers.map((layer) => ({ value: layer.id, label: `${layer.name} · ${layer.kind}` }))}
  onChange={(value) => setLayerId(value)} />
            <Select label="Mode" data-cut-motion-tracking-mode value={mode} availability={pickAnswer}
  options={[{ value: 'point', label: 'Point · position' }, { value: 'planar', label: 'Planar · perspective' }]}
  onChange={(value) => setMode(value as MotionTrackingMode)} />
            <Select label="Sample" data-cut-motion-tracking-sample value={String(everyMs)} availability={pickAnswer}
  options={[50, 100, 200, 500].map((ms) => ({ value: String(ms), label: `${ms} ms` }))}
  onChange={(value) => setEveryMs(Number(value))} />
          </div>
          <fieldset className="insp__motion-region" data-cut-motion-tracking-region>
            <legend>Seed region · frame %</legend>
            {(['x', 'y', 'width', 'height'] as const).map((field) => (
              <NumberField
                key={field}
                size="sm"
                data-cut-motion-tracking-region-field={field}
                label={field === 'width' ? 'W' : field === 'height' ? 'H' : field.toUpperCase()}
                min={field === 'width' || field === 'height' ? 1 : 0}
                max={100}
                step={1}
                invalid={!normalizedRegion}
                value={region[field]}
                onPreview={(value) => setRegionField(field, value)}
                onCommit={(value) => setRegionField(field, value)}
              />
            ))}
          </fieldset>
          {!normalizedRegion && <p className="insp__motion-warning" role="alert">Keep the region inside the frame (0 to 100 %).</p>}
          <div className="insp__motion-actions">
            <Button variant="primary" data-cut-motion-tracking-analyze data-cut-action="motion-tracking-analyze" busy={busy === 'analyze'} availability={analyzeAnswer} onClick={() => void analyze()}>{busy === 'analyze' ? 'Analyzing…' : 'Analyze'}</Button>
            <Button data-cut-motion-tracking-inspect busy={busy === 'inspect'} availability={inspectAnswer} onClick={() => void inspect()}>Inspect</Button>
            <Button data-cut-motion-tracking-apply data-cut-action="motion-tracking-apply" busy={busy === 'apply'} availability={applyAnswer} onClick={() => void apply()}>{busy === 'apply' ? 'Applying…' : 'Apply stabilization'}</Button>
            <Button data-cut-motion-tracking-verify busy={busy === 'verify'} availability={verifyAnswer} onClick={() => void verify()}>Verify</Button>
            <Button data-cut-motion-tracking-detach data-cut-action="motion-tracking-detach" busy={busy === 'detach'} availability={detachAnswer} onClick={() => void detach()}>Detach</Button>
          </div>
          {attachedLayerId && <p className="insp__motion-note">Attached to <strong>{attachedLayerId}</strong>{link.tracking?.fidelity ? ` · ${link.tracking.fidelity}` : ''}</p>}
        </AvailabilityGroup>
      )}
      {note && <p className="insp__motion-note" role="status" data-cut-motion-tracking-status>{note}</p>}
    </div>
  )
}
