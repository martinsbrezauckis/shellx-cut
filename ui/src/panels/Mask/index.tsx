// panels/Mask — the human UI for edit.add_mask / edit.redact: a REGION-blur /
// privacy-mask drawer. The engine verbs shipped + pass every coverage gate, but a
// human needs presets and duration controls rather than raw verb names. This adds
// the on-canvas drawing UI plus beginner-facing privacy workflows.
//
// SHAPE: a DOCKED side panel, NOT a drawer with a scrim like the other tools. A scrim
// is a full-screen backdrop with onMouseDown=close, so it would intercept the very
// first draw gesture on the preview and close the panel — the same reason the
// Inspector's "Draw region" works only because it lives in the scrim-less rail. So
// the Mask panel docks at the right (a docked Drawer without a scrim) and leaves the preview fully interactive for drawing.
//
// FLOW (drawer owns the controls + the verb; the preview owns the geometry):
//   • On open with a BASE-track video clip selected, it ARMS the preview draw
//     (cut:mask-draw {active, clip, shape, nonce}) and seeks the playhead onto the
//     clip so what's being masked is visible.
//   • The user draws a rect / ellipse / polygon on the preview (Preview/MaskOverlay,
//     the TransformHandles pattern); the overlay reports the verb-ready geometry back
//     (cut:mask-geometry) — we cache it and gate Apply on `ready`.
//   • Apply → edit.add_mask for whole-clip masks or edit.redact{range_ms} for
//     timed privacy. The panel flips the preview to the COMPOSED frame
//     (cut:show-composed) so the blurred / pixelated / blacked region is visible.
//
// HONEST surfacing: masks render on the BASE (first) video track only (the engine
// refuses an overlay clip), so with no clip or a non-base clip the drawer's body is
// ONE sentence (preview.mask-needs-base-clip) and no controls. Errors are never
// swallowed (a Notice). Every control carries a
// data-cut-mask-* hook for the Debug API + the full-coverage gate.
//
// Callers: App.tsx (activeDrawer === 'mask'). Deps: lib/client (callVerb), Timeline/
// layout (clip placement → seek), Preview/MaskOverlay (the shared geometry types),
// ./mask.css (the docked shell + .mk-* overlay).

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { callVerb, type Project } from '../../lib/client'
import { baseVideoTrackId } from '../../lib/layerStack'
import { layoutTrack } from '../Timeline/layout'
import type { MaskShape, MaskGeometry } from '../Preview/MaskOverlay'
import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import { Checkbox, Segmented } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { EmptyState, Notice } from '../../ds/feedback'
import { NumberField, Slider } from '../../ds/inputs'
import { AvailabilityGroup, availabilitySentence, useControl } from '../../lib/availability'
import { publishUserActionHint } from '../../lib/userActionFeedback'
import './mask.css'

export interface MaskDrawerProps {
  project: Project | null
  /** The currently-selected clip id (App passes selectedClipIds[0]). */
  clipId: string | null
  playheadMs: number
  /** Seek the playhead (so the masked clip is visible while drawing). */
  onSeek: (atMs: number) => void
  onClose: () => void
}

type Effect = 'blur' | 'pixelate' | 'black'
type RedactMode = 'blur' | 'pixelate' | 'box'
type MaskPreset = 'face' | 'rectangle' | 'plate' | 'custom'
type DurationMode = 'whole' | 'timed'
type Result =
  | { kind: 'applied'; effect: Effect; shape: MaskShape; ops: number; timed: boolean; rangeMs?: [number, number] }
  | { kind: 'cleared' }

const SHAPES: { id: MaskShape; label: string }[] = [
  { id: 'rect', label: 'Rectangle' },
  { id: 'ellipse', label: 'Ellipse' },
  { id: 'polygon', label: 'Polygon' },
]
const MASK_PRESETS: { id: MaskPreset; label: string; shape: MaskShape; effect: Effect; strength: number; feather: number; hint: string }[] = [
  { id: 'face', label: 'Blur face', shape: 'ellipse', effect: 'blur', strength: 25, feather: 0.03, hint: 'Draw an oval around a face.' },
  { id: 'rectangle', label: 'Blur rectangle', shape: 'rect', effect: 'blur', strength: 18, feather: 0.01, hint: 'Drag a box over a screen area, label, or object.' },
  { id: 'plate', label: 'Hide plate/text', shape: 'rect', effect: 'black', strength: 0, feather: 0, hint: 'Cover a license plate, address, or visible private text.' },
  { id: 'custom', label: 'Custom', shape: 'polygon', effect: 'pixelate', strength: 16, feather: 0, hint: 'Choose shape and effect yourself.' },
]
const EFFECTS: { id: Effect; label: string }[] = [
  { id: 'blur', label: 'Blur' },
  { id: 'pixelate', label: 'Pixelate' },
  { id: 'black', label: 'Black box' },
]
const MASK_EFFECT_COPY: Record<Effect, string> = {
  blur: 'blurred',
  pixelate: 'pixelated',
  black: 'blacked out',
}
// Per-effect strength: blur = gaussian sigma px (default 15), pixelate = mosaic
// block px (default 16); black ignores strength (a solid censor).
const STRENGTH: Record<Effect, { def: number; min: number; max: number; step: number; unit: string }> = {
  blur: { def: 15, min: 1, max: 60, step: 1, unit: 'px sigma' },
  pixelate: { def: 16, min: 4, max: 64, step: 1, unit: 'px block' },
  black: { def: 0, min: 0, max: 0, step: 1, unit: '' },
}
const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value))

export default function MaskDrawer({ project, clipId, playheadMs, onSeek, onClose }: MaskDrawerProps) {
  const [preset, setPreset] = useState<MaskPreset>('rectangle')
  const [shape, setShape] = useState<MaskShape>('rect')
  const [effect, setEffect] = useState<Effect>('blur')
  const [strength, setStrength] = useState<number>(STRENGTH.blur.def)
  const [feather, setFeather] = useState<number>(0)
  const [invert, setInvert] = useState<boolean>(false)
  const [durationMode, setDurationMode] = useState<DurationMode>('whole')
  const [durationSeconds, setDurationSeconds] = useState<number>(5)
  // The Seconds field has typed text that is not committed yet (Enter or leaving the field commits it).
  const [secondsEditing, setSecondsEditing] = useState(false)
  const [geometry, setGeometry] = useState<MaskGeometry | null>(null)
  const [drawNonce, setDrawNonce] = useState(0)
  // Which of the two verbs is running (Apply and Remove block each other).
  const [working, setWorking] = useState<'apply' | 'remove' | null>(null)
  const busy = working !== null
  const [err, setErr] = useState<string | null>(null)
  const [result, setResult] = useState<Result | null>(null)

  // Resolve the renderer-owned BASE (first non-empty) video track + whether the selection sits on it — masks
  // render on the base track only (the engine refuses an overlay clip with a clear
  // error, so we gate up front rather than fail on Apply).
  const baseTrack = useMemo(() => {
    const id = baseVideoTrackId(project?.tracks ?? [])
    return id ? project?.tracks.find((track) => track.id === id) ?? null : null
  }, [project])
  const baseClipIds = useMemo(() => {
    const s = new Set<string>()
    for (const c of baseTrack?.clips ?? []) if ('id' in c) s.add(c.id)
    return s
  }, [baseTrack])
  const onBase = !!clipId && baseClipIds.has(clipId)
  const clip = onBase ? clipId : null

  const clipPlacement = useMemo(() => {
    if (!clip || !baseTrack) return null
    return layoutTrack(baseTrack).find((i) => i.id === clip) ?? null
  }, [clip, baseTrack])

  const timedRange = useMemo<[number, number] | null>(() => {
    if (durationMode !== 'timed' || !clipPlacement) return null
    const start = Math.round(clamp(playheadMs - clipPlacement.startMs, 0, clipPlacement.durMs))
    const durationMs = Math.round(clamp(durationSeconds, 0.5, 120) * 1000)
    const end = Math.min(clipPlacement.durMs, start + durationMs)
    return end > start ? [start, end] : null
  }, [durationMode, clipPlacement, playheadMs, durationSeconds])

  const durationSummary = timedRange
    ? `${(timedRange[0] / 1000).toFixed(1)}s to ${(timedRange[1] / 1000).toFixed(1)}s in this clip`
    : 'Move the playhead inside the selected clip.'

  // Receive the live geometry the preview overlay draws (verb-ready points + ready).
  useEffect(() => {
    const onGeom = (e: Event) => setGeometry((e as CustomEvent).detail as MaskGeometry)
    document.addEventListener('cut:mask-geometry', onGeom)
    return () => document.removeEventListener('cut:mask-geometry', onGeom)
  }, [])

  // ARM the preview draw for the active clip + shape; re-arm on a shape change or a
  // "Clear shape" (drawNonce) — the nonce keys a fresh MaskOverlay so the shape resets.
  // Disarm on close / no-base-clip. Mirrors the Inspector's cut:redact-draw arm.
  const nonceForArm = drawNonce
  useEffect(() => {
    if (!clip) {
      document.dispatchEvent(new CustomEvent('cut:mask-draw', { detail: { active: false } }))
      return
    }
    document.dispatchEvent(new CustomEvent('cut:mask-draw', { detail: { active: true, clip, shape, nonce: nonceForArm } }))
    return () => { document.dispatchEvent(new CustomEvent('cut:mask-draw', { detail: { active: false } })) }
  }, [clip, shape, nonceForArm])

  // On a new active clip, seek the playhead onto it so the stage shows the clip being
  // masked (the draw surface + the Apply result are then both visible). Once per clip.
  const seekedFor = useRef<string | null>(null)
  useEffect(() => {
    if (!clip || !baseTrack || seekedFor.current === clip) return
    if (clipPlacement) { onSeek(Math.round(clipPlacement.startMs + Math.min(250, clipPlacement.durMs / 2))); seekedFor.current = clip }
  }, [clip, baseTrack, clipPlacement, onSeek])

  const applyPreset = (p: (typeof MASK_PRESETS)[number]) => {
    setPreset(p.id)
    if (p.shape !== shape) {
      setGeometry(null)
      setDrawNonce((n) => n + 1)
    }
    setShape(p.shape)
    setEffect(p.effect)
    setStrength(p.strength)
    setFeather(p.feather)
    setInvert(false)
    setErr(null)
    setResult(null)
  }
  const changeShape = (s: MaskShape) => {
    if (s === shape) return
    setPreset('custom')
    setShape(s)
    setGeometry(null)
    setResult(null)
  }
  const changeEffect = (next: Effect) => {
    if (next === effect) return
    setPreset('custom')
    setEffect(next)
    setStrength(STRENGTH[next].def)
    setResult(null)
  }
  const clearShape = () => { setGeometry(null); setResult(null); setDrawNonce((n) => n + 1) }

  const ready = !!geometry?.ready
  // Greying (GREYING.md): Apply waits for a drawn region; Apply and Remove block each other while one runs.
  const applyAnswer = useControl('mask-apply', { 'preview.mask-busy': !!clip && working === 'remove', 'preview.no-region': !!clip && !ready })
  const removeAnswer = useControl('mask-remove', { 'preview.mask-busy': !!clip && working === 'apply' })

  // Apply → edit.add_mask for the whole clip, or edit.redact with range_ms for a
  // privacy mask that starts at the current playhead.
  const apply = useCallback(async () => {
    if (!clip || !geometry?.ready || busy) return
    // The playhead moves all the time, so the button stays ready (it would blink
    // grey) and the refusal after the click says what to do (P6).
    if (durationMode === 'timed' && !timedRange) {
      publishUserActionHint('Move the playhead onto the selected clip first.')
      return
    }
    setWorking('apply'); setErr(null); setResult(null)
    try {
      let r
      if (durationMode === 'timed' && timedRange) {
        const mode: RedactMode = effect === 'black' ? 'box' : effect
        const base = {
          clip,
          shape: geometry.shape,
          points: geometry.points,
          feather: +feather.toFixed(4),
          invert,
          mode,
          range_ms: timedRange,
          rationale: `mask drawer: timed ${invert ? 'inverted ' : ''}${mode} ${geometry.shape} region`,
        }
        r = await callVerb('edit.redact', effect !== 'black' ? { ...base, strength } : base)
      } else {
        // black is a solid censor (no strength); blur/pixelate carry their strength.
        const base = {
          clip,
          shape: geometry.shape,
          points: geometry.points,
          feather: +feather.toFixed(4),
          invert,
          effect,
          rationale: `mask drawer: ${invert ? 'inverted ' : ''}${effect} ${geometry.shape} region`,
        }
        r = await callVerb('edit.add_mask', effect !== 'black' ? { ...base, strength } : base)
      }
      setWorking(null)
      if (r.ok) {
        setResult({ kind: 'applied', effect, shape: geometry.shape, ops: r.op_ids?.length ?? 0, timed: durationMode === 'timed', rangeMs: timedRange ?? undefined })
        document.dispatchEvent(new CustomEvent('cut:show-composed'))
      } else {
        setErr(r.error?.message ?? r.error?.suggested_action ?? 'The mask could not be applied. Try again.')
      }
    } catch {
      setWorking(null)
      setErr('Cut could not be reached. Try again.')
    }
  }, [clip, geometry, busy, durationMode, timedRange, feather, invert, effect, strength])

  // Remove any mask on the clip (edit.add_mask{enabled:false}).
  const remove = useCallback(async () => {
    if (!clip || busy) return
    setWorking('remove'); setErr(null); setResult(null)
    try {
      const r = await callVerb('edit.add_mask', { clip, enabled: false, rationale: 'mask drawer: clear mask' })
      setWorking(null)
      if (r.ok) { setResult({ kind: 'cleared' }); document.dispatchEvent(new CustomEvent('cut:show-composed')) }
      else setErr(r.error?.message ?? 'The mask could not be removed. Try again.')
    } catch {
      setWorking(null)
      setErr('Cut could not be reached. Try again.')
    }
  }, [clip, busy])

  // Escape closes the docked drawer, unless the Seconds field is mid-edit (typed text not yet committed): then it only
  // leaves the field, keeping the number as Enter would, and the next Escape closes.
  const leave = (reason: string) => {
    const field = document.activeElement
    if (reason === 'escape' && secondsEditing && field instanceof HTMLInputElement && field.hasAttribute('data-cut-mask-duration-seconds-input')) {
      field.blur()
      return
    }
    onClose()
  }

  const drawHint =
    shape === 'polygon'
      ? 'Click on the preview to drop points (3 or more); drag a point to adjust.'
      : 'Drag a region on the preview; drag a corner to resize, the body to move.'

  const actions = clip ? (
    <div className="mk-actions">
      <Button
        variant="primary"
        icon={<Icon name="mask" size={14} />}
        data-cut-action="mask-apply"
        data-cut-mask-apply
        tooltip="Apply mask to this clip"
        busy={working === 'apply'}
        availability={applyAnswer}
        onClick={() => void apply()}
      >
        {working === 'apply' ? 'Applying' : 'Apply mask'}
      </Button>
      <Button
        data-cut-action="mask-remove"
        data-cut-mask-remove
        tooltip="Remove the mask from this clip"
        busy={working === 'remove'}
        availability={removeAnswer}
        onClick={() => void remove()}
      >
        {working === 'remove' ? 'Removing' : 'Remove mask'}
      </Button>
    </div>
  ) : null

  return (
    <Drawer
      modal={false}
      className="mk-drawer"
      data-cut-panel="mask"
      data-cut-mask
      data-cut-mask-open="true"
      data-cut-mask-ready={ready ? 'true' : 'false'}
      aria-label="Mask and privacy"
      title={<><Icon name="mask" size={16} tone="brand" /> Mask / privacy</>}
      description="Blur, pixelate, or cover part of the selected clip. Draw the area on the preview, then apply it here."
      closeProps={{ 'data-cut-mask-close': '' }}
      onClose={leave}
      footer={actions}
    >
      <div className="mk-body-fields" data-cut-mask-body>
        {err && <Notice tone="error" live="assertive" data-cut-mask-error>{err}</Notice>}

        {/* No base-track clip: the drawer's body is ONE sentence (the group's Empty state) and no controls. */}
        <AvailabilityGroup
          id="mask-start"
          conditions={{ 'preview.mask-needs-base-clip': !clip }}
          blocked="replace"
          renderEmpty={(answer, line) => (
            <EmptyState form="rail" variant="no-selection" answer={answer} group={line.group} id={line.id} data-cut-mask-noclip />
          )}
        >
          <>
            <p className="mk-clip" data-cut-mask-clip={clip}>
              Masking <strong>{clip}</strong> · {drawHint}
            </p>

            {/* QUICK ACTIONS. */}
            <section className="mk-field" aria-label="Quick mask action">
              <span className="mk-field-label">Quick action</span>
              <div className="mk-presets" data-cut-mask-presets>
                {MASK_PRESETS.map((p) => (
                  <Button
                    key={p.id}
                    data-cut-mask-preset={p.id}
                    pressed={preset === p.id}
                    tooltip={p.hint}
                    onClick={() => applyPreset(p)}
                  >
                    {p.label}
                  </Button>
                ))}
              </div>
            </section>

            {/* SHAPE kind. */}
            <div className="mk-field">
              <span className="mk-field-label">Shape</span>
              <Segmented
                label="Mask shape"
                size="sm"
                block
                data-cut-mask-shape-seg
                value={shape}
                onChange={(next) => changeShape(next as MaskShape)}
                options={SHAPES.map((s) => ({ value: s.id, label: s.label, props: { 'data-cut-mask-shape-kind': s.id } }))}
              />
            </div>

            {/* Draw status + clear-shape. The sentence is the rule's (one condition, one sentence). */}
            <div className="mk-drawstatus" data-cut-mask-drawstatus={ready ? 'ready' : 'empty'}>
              <span className={`mk-dot ${ready ? 'mk-dot--on' : ''}`} aria-hidden="true" />
              <span className="mk-drawstatus-text">
                {ready ? 'Region drawn — ready to apply' : availabilitySentence('preview.no-region')}
              </span>
              {!!geometry?.points.length && (
                <Button
                  size="sm"
                  data-cut-mask-clear-shape
                  tooltip="Discard the drawn region and start over"
                  onClick={clearShape}
                >
                  Clear shape
                </Button>
              )}
            </div>

            {/* EFFECT. */}
            <div className="mk-field">
              <span className="mk-field-label">Effect</span>
              <Segmented
                label="Mask effect"
                size="sm"
                block
                data-cut-mask-effect-seg
                value={effect}
                onChange={(next) => changeEffect(next as Effect)}
                options={EFFECTS.map((eo) => ({ value: eo.id, label: eo.label, props: { 'data-cut-mask-effect': eo.id } }))}
              />
            </div>

            {/* STRENGTH (blur/pixelate only — black is a solid censor: hidden by kind). */}
            {effect !== 'black' && (
              <Slider
                label={`Strength ${strength} ${STRENGTH[effect].unit}`}
                data-cut-mask-strength
                min={STRENGTH[effect].min}
                max={STRENGTH[effect].max}
                step={STRENGTH[effect].step}
                value={strength}
                formatValue={(n) => `${n} ${STRENGTH[effect].unit}`}
                onChange={(n) => { setPreset('custom'); setStrength(n) }}
              />
            )}

            {/* FEATHER (soft edge, fraction of frame height). */}
            <Slider
              label={`Feather ${(feather * 100).toFixed(1)}%`}
              data-cut-mask-feather
              min={0}
              max={0.25}
              step={0.005}
              value={feather}
              formatValue={(n) => `${(n * 100).toFixed(1)}%`}
              onChange={(n) => { setPreset('custom'); setFeather(n) }}
            />

            {/* INVERT. */}
            <div data-cut-mask-invert-field>
              <Checkbox
                label={<>Invert — affect everything <em>outside</em> the shape</>}
                data-cut-mask-invert
                checked={invert}
                onChange={(e) => { setPreset('custom'); setInvert(e.target.checked) }}
              />
            </div>

            {/* DURATION. Whole clip uses edit.add_mask; timed privacy uses edit.redact. */}
            <section className="mk-field" data-cut-mask-duration aria-label="Mask duration">
              <span className="mk-field-label">Duration</span>
              <Segmented
                label="Mask duration mode"
                size="sm"
                block
                value={durationMode}
                onChange={(next) => setDurationMode(next as DurationMode)}
                options={[
                  { value: 'whole', label: 'Whole clip', props: { 'data-cut-mask-duration-mode': 'whole' } },
                  { value: 'timed', label: 'From playhead', props: { 'data-cut-mask-duration-mode': 'timed' } },
                ]}
              />
              {durationMode === 'timed' && (
                <>
                  <div data-cut-mask-duration-seconds>
                    <NumberField
                      label="Seconds"
                      size="sm"
                      data-cut-mask-duration-seconds-input
                      min={0.5}
                      max={120}
                      step={0.5}
                      value={durationSeconds}
                      outOfRange="clamp"
                      stepper
                      onDraftChange={() => setSecondsEditing(true)}
                      onPreview={(next) => { if (Number.isFinite(next)) setDurationSeconds(clamp(next, 0.5, 120)) }}
                      onCommit={(next) => { setSecondsEditing(false); if (next !== null && Number.isFinite(next)) setDurationSeconds(clamp(next, 0.5, 120)) }}
                    />
                  </div>
                  <p className="mk-note" data-cut-mask-duration-range>{durationSummary}</p>
                </>
              )}
            </section>

            {/* RESULT — the op landed; the preview now shows the masked region. */}
            {result && (
              <Notice
                tone="success"
                data-cut-mask-result
                data-cut-mask-result-kind={result.kind}
                title={result.kind === 'applied'
                  ? `Mask applied — ${result.effect} ${result.shape} region${result.timed && result.rangeMs ? ` · ${(result.rangeMs[0] / 1000).toFixed(1)}s-${(result.rangeMs[1] / 1000).toFixed(1)}s` : ''}${result.ops ? ` · ${result.ops} op${result.ops === 1 ? '' : 's'}` : ''}`
                  : 'Mask cleared from the clip'}
              >
                {result.kind === 'applied'
                  ? <>The preview is showing the <strong>composed</strong> frame — the region is now {MASK_EFFECT_COPY[result.effect]}.</>
                  : <>The clip is back to its original frame.</>}
              </Notice>
            )}
          </>
        </AvailabilityGroup>
      </div>
    </Drawer>
  )
}
