// panels/Layer — the layer / picture-in-picture drawer (UI for edit.transform +
// edit.reorder_track). Supports adding and arranging video over video. The
// engine already composites overlay video tracks (track
// order = z-order; ffmpeg overlay); this drawer is the human control surface:
// position / scale / OPACITY of an overlay clip, its stacking order (bring
// forward / send back), and "add a video layer".
//
// PLACEMENT: contextual to the selected video clip (like Grade) — a "Layer"
// button on the timeline toolbar that dispatches cut:open-layer. Seeds its sliders from the clip's
// current transform so re-opening edits from where the clip is. Identity (0,0,1,1) clears the
// transform (the clip composites full-frame). No live preview here: it fires the
// verb and the COMPOSED preview at the playhead shows the actual result.
//
// Greying (WP15, wp15b): with no project, or no video clip selected, the body is ONE sentence (group
// `layer-clip`). Opened without a clip the drawer is docked (the timeline stays usable, so a clip can be
// chosen; the form is keyed by the clip and re-seeds); opened with a clip it is modal. A clip on a locked
// track shows one line with [Unlock track] and greys every control in place (group `layer-edit`). The crop
// section says so while the picture size is still being read (group `layer-crop`). An edit that is running
// shows busy on the button that started it; nothing else greys for a moment.
//
// Callers: App.tsx (mounted when open, with the selected clip id + project).
// Deps: lib/client, ds/ (shared components).

import { useEffect, useMemo, useState } from 'react'
import { Button, IconButton, Switch } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { Select, Slider } from '../../ds/inputs'
import { Disclosure } from '../../ds/containers'
import { Notice } from '../../ds/feedback'
import { AvailabilityGroup, greyAnswer, useControl, type ControlAnswer } from '../../lib/availability'
import { callVerb, type KfInterp, type Project } from '../../lib/client'
import { Icon } from '../../icons'
import { trackOrderStatus, trackReorderTargetIndex } from '../Timeline/trackControlsModel'
import { closeThenOpenSurface } from '../toolpanel/openSurface'
import { emptyFor } from '../toolpanel/emptyFor'
import { failureSentence, NO_ANSWER, unlockTrack } from '../toolpanel/toolText'
import { mediaBasename } from '../../lib/mediaPath'
import {
  curvePoints, findPlacement, IDENTITY, KEN_BURNS_PRESETS, KF_INTERPS, KF_PARAMS, SLIDE_EDGES, SLIDE_MODES, sourceDims,
  type KenBurnsPreset, type LayerKfParam, type SlideEdge, type SlideMode,
} from './layerModel'
import '../toolpanel/toolpanel.css'
import './layer.css'

export interface LayerDrawerProps {
  project: Project | null
  /** The clip to edit (App passes selectedClipIds[0]). */
  clipId: string | null
  onClose: () => void
}

/** A tiny SVG sparkline of a keyframe track — clip time (x) vs value (y) — so the user sees the curve the renderer
 *  will interpolate (linear between points). Colours come from the stylesheet (tokens). */
function KfCurve({ points, maxT, lo, hi }: { points: { t_ms: number; value: number }[]; maxT: number; lo: number; hi: number }) {
  const W = 232, H = 52
  const placed = curvePoints(points, maxT, lo, hi, W, H)
  const poly = placed.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ')
  return (
    <svg className="ly-curve" data-cut-layer-kf-curve="" width={W} height={H} viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none">
      {points.length >= 2 && <polyline className="ly-curve__line" points={poly} fill="none" strokeWidth={1.5} />}
      {placed.map((p) => (
        <circle key={p.t_ms} className="ly-curve__dot" cx={p.x} cy={p.y} r={2.6} />
      ))}
      {points.length === 0 && (
        <text className="ly-curve__empty" x={W / 2} y={H / 2} textAnchor="middle" dominantBaseline="middle">no keyframes yet</text>
      )}
    </svg>
  )
}

/** A single layer/transform slider. Module-level (NOT defined inside the form) so the slider keeps a stable
 *  identity across renders — a component defined in the render body remounts on every change and interrupts
 *  the drag, making the slider stick mid-drag. */
function LayerSlider({ label, attr, value, set, min, max, step, fmt, availability }: {
  label: string; attr: string; value: number; set: (n: number) => void; min: number; max: number; step: number
  fmt?: (n: number) => string; availability?: ControlAnswer
}) {
  const show = fmt ?? ((n: number) => String(n))
  return (
    <div className="tp-field">
      <span className="tp-label">
        {label} <span className="tp-value" data-cut-layer-val={attr}>{show(value)}</span>
      </span>
      <Slider
        aria-label={label}
        data-cut-layer-input={attr}
        min={min}
        max={max}
        step={step}
        value={value}
        formatValue={show}
        availability={availability}
        onChange={set}
      />
    </div>
  )
}

const pct = (n: number) => `${Math.round(n * 100)}%`
const seconds = (n: number) => `${(n / 1000).toFixed(2)}s`
const pixels = (n: number) => `${Math.round(n)}px`

export default function LayerDrawer({ project, clipId, onClose }: LayerDrawerProps) {
  const place = useMemo(() => findPlacement(project, clipId), [project, clipId])
  // Docked when opened without a usable clip (so a clip can be chosen on the timeline), modal when opened with one.
  // Decided at open and never flipped: no scrim appears under the person's hand.
  const [docked] = useState(() => !place.found)
  return (
    <Drawer
      title="Layer / PiP"
      description="Position, crop, resize, reorder, reverse, freeze, or animate an overlay layer."
      modal={!docked}
      data-cut-layer=""
      data-cut-layer-open="true"
      scrimProps={{ 'data-cut-layer-scrim': '' }}
      closeProps={{ 'data-cut-layer-close': '' }}
      onClose={onClose}
    >
      <AvailabilityGroup
        id="layer-clip"
        conditions={{ 'project.none': !project, 'selection.no-video-clip': !place.found }}
        blocked="replace"
        renderEmpty={emptyFor(() => closeThenOpenSurface('projects', onClose), (answer) => (answer.rule === 'project.none' ? 'no-content' : 'no-selection'))}
      >
        <LayerForm key={clipId ?? 'none'} project={project} clipId={clipId} />
      </AvailabilityGroup>
    </Drawer>
  )
}

function LayerForm({ project, clipId }: { project: Project | null; clipId: string | null }) {
  const place = useMemo(() => findPlacement(project, clipId), [project, clipId])
  const order = useMemo(
    () => place.trackId ? trackOrderStatus(project?.tracks ?? [], place.trackId) : null,
    [place.trackId, project],
  )
  // Source pixel geometry (crop bounds) from the clip's asset probe.
  const dims = useMemo(() => sourceDims(project, place.assetId), [project, place.assetId])
  const fileName = useMemo(() => {
    const path = place.assetId ? project?.assets?.[place.assetId]?.path : undefined
    return path ? mediaBasename(path) : null
  }, [project, place.assetId])

  // Seed from the clip's current transform (or identity).
  const [x, setX] = useState(place.transform?.x ?? IDENTITY.x)
  const [y, setY] = useState(place.transform?.y ?? IDENTITY.y)
  const [scale, setScale] = useState(place.transform?.scale ?? IDENTITY.scale)
  const [opacity, setOpacity] = useState(place.transform?.opacity ?? IDENTITY.opacity)
  // Seed crop from the clip's current crop, or identity = whole source frame.
  const [cropX, setCropX] = useState(place.crop?.x ?? 0)
  const [cropY, setCropY] = useState(place.crop?.y ?? 0)
  const [cropW, setCropW] = useState(place.crop?.w ?? dims?.w ?? 0)
  const [cropH, setCropH] = useState(place.crop?.h ?? dims?.h ?? 0)
  // The picture size can arrive after the drawer opened: seed the whole frame then (it used to seed 0).
  useEffect(() => {
    if (dims && !place.crop && (cropW <= 0 || cropH <= 0)) { setCropX(0); setCropY(0); setCropW(dims.w); setCropH(dims.h) }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dims])
  // Motion (edit.reverse / edit.freeze / edit.animate) — seed from the clip.
  const [reverse, setReverse] = useState(place.reverse)
  const [freezeOn, setFreezeOn] = useState(place.freeze != null)
  const [freezeAt, setFreezeAt] = useState(place.freeze?.at_ms ?? 0)
  const [hasAnim, setHasAnim] = useState(place.animation != null)
  const [preset, setPreset] = useState<KenBurnsPreset>('zoom_in')
  const [amount, setAmount] = useState(0.3)
  // Animated-PiP slide (edit.slide) — slide the overlay IN from / OUT to a screen edge over a duration.
  const [slideEdge, setSlideEdge] = useState<SlideEdge>('left')
  const [slideMode, setSlideMode] = useState<SlideMode>('in')
  const [slideMs, setSlideMs] = useState(500)
  // Keyframes (edit.keyframe) — animate opacity / pos_x / pos_y / scale over the clip.
  const [kfParam, setKfParam] = useState<LayerKfParam>('opacity')
  const [kfInterp, setKfInterp] = useState<KfInterp>('linear')
  const [kfTime, setKfTime] = useState(0)
  const [kfValue, setKfValue] = useState(1)
  // Which of our own actions is running (the button that started it shows busy; a second click is ignored).
  const [busy, setBusy] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const [err, setErr] = useState<string | null>(null)

  const reset = () => { setX(IDENTITY.x); setY(IDENTITY.y); setScale(IDENTITY.scale); setOpacity(IDENTITY.opacity) }
  /** Reset the crop sliders to the whole source frame; applying that clears the stored crop server-side
   *  (identity crop = no crop). Slider-only, like Reset. */
  const resetCrop = () => { if (dims) { setCropX(0); setCropY(0); setCropW(dims.w); setCropH(dims.h) } }

  /** Run one verb: busy on the starter, the receipt or the plain failure, and the composed preview. */
  const run = async (key: string, what: string, call: () => Promise<{ ok: boolean }>, done: () => void, show = true) => {
    if (busy) return
    setBusy(key); setErr(null); setNote(null)
    try {
      const r = await call()
      if (r.ok) {
        done()
        if (show) document.dispatchEvent(new CustomEvent('cut:show-composed'))
      } else setErr(failureSentence(what))
    } catch { setErr(NO_ANSWER) } finally { setBusy(null) }
  }
  const editable = place.found && !place.locked

  /** Apply the source crop (edit.crop, SOURCE px). Clamp to the source geometry so we never send an
   *  out-of-bounds rect; an identity crop (origin + full size) clears the stored crop. */
  const applyCrop = () => {
    if (!editable || !clipId || !dims) return
    const w = Math.max(1, Math.min(Math.round(cropW), dims.w))
    const x0 = Math.max(0, Math.min(Math.round(cropX), dims.w - w))
    const h = Math.max(1, Math.min(Math.round(cropH), dims.h))
    const y0 = Math.max(0, Math.min(Math.round(cropY), dims.h - h))
    void run('crop', 'crop', () => callVerb('edit.crop', { clip: clipId, x: x0, y: y0, w, h, rationale: 'user: crop source rectangle' }), () => {
      const cleared = x0 === 0 && y0 === 0 && w === dims.w && h === dims.h
      setNote(cleared ? 'Crop cleared.' : 'Crop applied. Scrub the preview to see it.')
    })
  }

  const applyTransform = () => {
    if (!editable || !clipId) return
    void run('transform', 'layer change', () => callVerb('edit.transform', {
      clip: clipId,
      x: +x.toFixed(3),
      y: +y.toFixed(3),
      scale: +scale.toFixed(3),
      opacity: +opacity.toFixed(3),
      rationale: 'user: layer / PiP transform',
    }), () => setNote('Layer updated. Scrub the preview to see it.'))
  }

  // Reorder the clip's track ±1 in the stack (bring forward / send back).
  const reorder = (delta: 1 | -1) => {
    if (!editable || !place.trackId) return
    const target = trackReorderTargetIndex(project?.tracks ?? [], place.trackId, delta > 0 ? 'forward' : 'back')
    if (target == null) return
    void run(delta > 0 ? 'forward' : 'back', 'change of order', () => callVerb('edit.reorder_track', {
      track: place.trackId!,
      index: target,
      rationale: `user: ${delta > 0 ? 'bring layer forward' : 'send layer back'}`,
    }), () => setNote(delta > 0 ? 'Brought forward.' : 'Sent back.'))
  }

  const addLayer = () => {
    void run('add', 'new layer', () => callVerb('edit.add_track', { kind: 'video', rationale: 'user: add video layer' }),
      () => setNote('Empty video layer added. Drag a clip onto it.'), false)
  }

  // --- Motion: reverse / freeze / Ken Burns (edit.reverse/freeze/animate) ----

  /** Toggle reverse playback. enabled:false clears it. */
  const applyReverse = (next: boolean) => {
    if (!editable || !clipId) return
    void run('reverse', 'change', () => callVerb('edit.reverse', { clip: clipId, enabled: next, rationale: 'user: reverse clip' }), () => {
      setReverse(next)
      setNote(next ? 'Clip reversed. Render or scrub to see it play backward.' : 'Reverse cleared.')
    }, false)
  }

  /** Toggle freeze-frame at the chosen offset. enabled:false clears it. */
  const applyFreeze = (on: boolean) => {
    if (!editable || !clipId) return
    void run('freeze', 'freeze', () => callVerb('edit.freeze', { clip: clipId, at_ms: Math.round(freezeAt), enabled: on, rationale: 'user: freeze frame' }), () => {
      setFreezeOn(on)
      setNote(on ? 'Freeze applied. The clip holds that frame; its audio plays on.' : 'Freeze cleared.')
    })
  }

  /** Apply a Ken Burns preset (zoom/pan) at the chosen amount. */
  const applyAnimate = () => {
    if (!editable || !clipId) return
    void run('animate', 'pan or zoom', () => callVerb('edit.animate', { clip: clipId, preset, amount: +amount.toFixed(2), rationale: 'user: ken burns' }), () => {
      setHasAnim(true)
      setNote('Pan or zoom applied. Render or scrub to see it.')
    }, false)
  }

  /** Clear any Ken Burns animation (edit.animate enabled:false). */
  const clearAnimate = () => {
    if (!editable || !clipId) return
    void run('clear-animate', 'change', () => callVerb('edit.animate', { clip: clipId, enabled: false, rationale: 'user: clear ken burns' }), () => {
      setHasAnim(false)
      setNote('Pan or zoom cleared.')
    }, false)
  }

  /** Apply an animated slide (edit.slide) — slide the overlay in from / out to the chosen edge over `slideMs`. */
  const applySlide = () => {
    if (!editable || !clipId) return
    void run('slide', 'slide', () => callVerb('edit.slide', {
      clip: clipId,
      edge: slideEdge,
      mode: slideMode,
      slide_ms: Math.round(slideMs),
      rationale: `user: slide ${slideMode} from ${slideEdge}`,
    }), () => setNote(`Slide ${slideMode} ${SLIDE_EDGES.find((e) => e.value === slideEdge)?.label.toLowerCase() ?? slideEdge}, ${(slideMs / 1000).toFixed(2)} s. Scrub the preview to see it move.`))
  }

  // --- Keyframes (edit.keyframe): the selected param's points, sorted by time.
  const kfMeta = KF_PARAMS.find((p) => p.value === kfParam)!
  const kfPoints = useMemo(
    () => (place.keyframes.find((k) => k.param === kfParam)?.points ?? []).slice().sort((a, b) => a.t_ms - b.t_ms),
    [place.keyframes, kfParam],
  )
  /** SET the selected param's full point list (edit.keyframe replaces the track), with the chosen easing curve
   *  (one interp per track). `interp` is passable so the easing list can re-apply on change without waiting for state. */
  const applyKf = (points: { t_ms: number; value: number }[], interp: KfInterp = kfInterp) => {
    if (!editable || !clipId) return
    void run('kf', 'keyframes', () => callVerb('edit.keyframe', { clip: clipId, param: kfParam, points, interp, rationale: `user: keyframe ${kfParam} (${interp})` }),
      () => setNote(points.length ? `Keyframes set: ${points.length} point${points.length === 1 ? '' : 's'}.` : 'Keyframes cleared.'))
  }
  /** Add/replace a point at the chosen time with the chosen value. */
  const addKfPoint = () => {
    const t = Math.round(kfTime)
    const pts = kfPoints.filter((p) => p.t_ms !== t).concat([{ t_ms: t, value: +kfValue.toFixed(3) }]).sort((a, b) => a.t_ms - b.t_ms)
    applyKf(pts)
  }
  const removeKfPoint = (t: number) => applyKf(kfPoints.filter((p) => p.t_ms !== t))
  const clearKf = () => applyKf([])
  /** Switch the edited param + reset the value input to that param's default, and seed the easing list from that
   *  param's stored track (so it reflects reality). */
  const switchKfParam = (p: LayerKfParam) => {
    setKfParam(p)
    setKfValue(KF_PARAMS.find((m) => m.value === p)!.def)
    setKfInterp(place.keyframes.find((k) => k.param === p)?.interp ?? 'linear')
  }
  /** Change the easing curve. If the track already has points, re-apply them with the new interp at once. */
  const switchKfInterp = (i: KfInterp) => {
    setKfInterp(i)
    if (kfPoints.length > 0) applyKf(kfPoints, i)
  }

  // A locked track greys every control of the clip in place (the group's one line explains it); the group's answer
  // wins over a control's own. The controls below take this answer; their own grey (nothing to clear, end of the stack) applies otherwise.
  const lock: ControlAnswer | undefined = useMemo(() => {
    const own = greyAnswer({ 'track.locked': place.locked })
    return own.state === 'ready' ? undefined : { ...own, group: 'layer-edit' }
  }, [place.locked])
  const clearPanZoom = useControl('layer-kenburns-clear', { 'drawers.layer-no-pan-zoom': !hasAnim })
  const clearKeyframes = useControl('layer-kf-clear', { 'drawers.layer-no-keyframes': kfPoints.length === 0 })
  const forward = useControl('layer-forward', { 'track.at-front': !!order && !order.canMoveForward })
  const back = useControl('layer-back', { 'track.at-back': !!order && !order.canMoveBack })
  const effective = (own: ControlAnswer): ControlAnswer | undefined => lock ?? (own.state === 'ready' ? undefined : own)
  const quiet = (key: string) => (busy === key ? 'quiet' as const : undefined)

  return (
    <div className="tp-stack">
      <p className="tp-note" data-cut-layer-clip="">
        Layer settings for {fileName ?? 'this clip'}.
      </p>
      {place.isBaseVideo && (
        <Notice tone="info" form="panel">
          <span data-cut-layer-base-note="">
            This is the <strong>base layer</strong>, at the bottom of the stack. Position and size place it over the black canvas.
          </span>
        </Notice>
      )}

      <AvailabilityGroup
        id="layer-edit"
        conditions={{ 'track.locked': place.locked }}
        blocked="grey"
        onNext={() => void unlockTrack(place.trackId)}
      >
        <div className="tp-stack" data-cut-layer-edit-fieldset="">
          <Disclosure title="Position and size" defaultOpen data-cut-layer-position-toggle="" containerProps={{ 'data-cut-layer-position-section': '' }}>
            <div className="tp-stack">
              <LayerSlider label="Size" attr="scale" value={scale} set={setScale} min={0.1} max={1} step={0.01} fmt={pct} availability={lock} />
              <LayerSlider label="Left to right" attr="x" value={x} set={setX} min={0} max={1} step={0.01} fmt={pct} availability={lock} />
              <LayerSlider label="Top to bottom" attr="y" value={y} set={setY} min={0} max={1} step={0.01} fmt={pct} availability={lock} />
              <LayerSlider label="Opacity" attr="opacity" value={opacity} set={setOpacity} min={0} max={1} step={0.01} fmt={pct} availability={lock} />
              <div className="tp-row">
                <div className="tp-grow">
                  <Button variant="primary" block data-cut-layer-apply availability={lock} busy={busy === 'transform'} onClick={applyTransform}>
                    {busy === 'transform' ? 'Applying…' : 'Apply layer'}
                  </Button>
                </div>
                <Button variant="quiet" data-cut-layer-reset availability={lock} onClick={reset}>Reset</Button>
              </div>
            </div>
          </Disclosure>

          {/* Crop — keep a source rectangle in pixels, e.g. trim a baked-in letterbox or combine elements from two
              sources. crop -> conform -> transform, so it composes with the PiP transform above. */}
          <Disclosure title="Crop" data-cut-layer-crop-toggle="" containerProps={{ 'data-cut-layer-crop-section': '' }}>
            <AvailabilityGroup id="layer-crop" conditions={{ 'drawers.layer-size-unread': !dims }} blocked="replace">
              {dims && (
                <div className="tp-stack">
                  <span className="tp-value" data-cut-layer-val="crop_src">{dims.w}×{dims.h}px</span>
                  <LayerSlider label="Crop from the left" attr="crop_x" value={cropX} set={setCropX} min={0} max={dims.w} step={1} fmt={pixels} availability={lock} />
                  <LayerSlider label="Crop from the top" attr="crop_y" value={cropY} set={setCropY} min={0} max={dims.h} step={1} fmt={pixels} availability={lock} />
                  <LayerSlider label="Crop width" attr="crop_w" value={cropW} set={setCropW} min={1} max={dims.w} step={1} fmt={pixels} availability={lock} />
                  <LayerSlider label="Crop height" attr="crop_h" value={cropH} set={setCropH} min={1} max={dims.h} step={1} fmt={pixels} availability={lock} />
                  <div className="tp-row">
                    <div className="tp-grow">
                      <Button variant="primary" block data-cut-layer-crop-apply availability={lock} busy={busy === 'crop'} onClick={applyCrop}>
                        {busy === 'crop' ? 'Applying…' : 'Apply crop'}
                      </Button>
                    </div>
                    <Button variant="quiet" data-cut-layer-crop-reset availability={lock} onClick={resetCrop}>Reset</Button>
                  </div>
                </div>
              )}
            </AvailabilityGroup>
          </Disclosure>

          {/* Motion — reverse / freeze / Ken Burns (edit.reverse / edit.freeze / edit.animate). Per-clip playback + animation; CPU-only at render. */}
          <Disclosure title="Motion" data-cut-layer-motion-toggle="" containerProps={{ 'data-cut-layer-motion-section': '' }}>
            <div className="tp-stack">
              <Switch label="Play backward" data-cut-layer-reverse checked={reverse} availability={lock} busy={quiet('reverse')} onChange={(e) => applyReverse(e.target.checked)} />
              <Switch label="Freeze frame" data-cut-layer-freeze checked={freezeOn} availability={lock} busy={quiet('freeze')} onChange={(e) => applyFreeze(e.target.checked)} />
              {place.srcSpanMs > 0 && (
                <>
                  <LayerSlider label="Freeze at" attr="freeze_at" value={freezeAt} set={setFreezeAt} min={0} max={place.srcSpanMs} step={10} fmt={seconds} availability={lock} />
                  <p className="tp-note">Choose the time, then turn Freeze frame on.</p>
                </>
              )}

              {/* Ken Burns — preset + amount + apply/clear. */}
              <Select
                label="Pan or zoom"
                data-cut-layer-kenburns-preset
                value={preset}
                availability={lock}
                onChange={(v) => setPreset(v as KenBurnsPreset)}
                options={KEN_BURNS_PRESETS.map((p) => ({ value: p.value, label: p.label }))}
              />
              <LayerSlider label="Amount" attr="kenburns_amount" value={amount} set={setAmount} min={0.05} max={1} step={0.05} fmt={(n) => (Number.isFinite(n) ? `${n.toFixed(2)}×` : '')} availability={lock} />
              <div className="tp-row">
                <div className="tp-grow">
                  <Button block data-cut-layer-kenburns-apply availability={lock} busy={busy === 'animate'} onClick={applyAnimate}>
                    {busy === 'animate' ? 'Applying…' : 'Apply pan or zoom'}
                  </Button>
                </div>
                <Button variant="quiet" data-cut-action="layer-kenburns-clear" data-cut-layer-kenburns-clear availability={effective(clearPanZoom)} busy={busy === 'clear-animate'} onClick={clearAnimate}>
                  Clear
                </Button>
              </div>

              {/* Animated slide-in / slide-out (edit.slide) — the easy path vs hand-authoring pos_x/pos_y keyframes. */}
              <div className="tp-section" data-cut-layer-slide-section="">
                <span className="tp-label">Slide in or out</span>
                <div className="tp-pair">
                  <Select label="Edge" data-cut-layer-slide-edge value={slideEdge} availability={lock} onChange={(v) => setSlideEdge(v as SlideEdge)} options={SLIDE_EDGES} />
                  <Select label="Direction" data-cut-layer-slide-mode value={slideMode} availability={lock} onChange={(v) => setSlideMode(v as SlideMode)} options={SLIDE_MODES} />
                </div>
                <LayerSlider
                  label="Slide duration"
                  attr="slide_ms"
                  value={slideMs}
                  set={setSlideMs}
                  min={100}
                  max={Math.max(2000, place.srcSpanMs || 2000)}
                  step={50}
                  fmt={seconds}
                  availability={lock}
                />
                <Button block data-cut-action="edit-slide" data-cut-layer-slide-apply availability={lock} busy={busy === 'slide'} onClick={applySlide}>
                  {busy === 'slide' ? 'Applying…' : `Apply slide ${slideMode}`}
                </Button>
              </div>
            </div>
          </Disclosure>

          {/* Keyframes — animate opacity / position over the clip (edit.keyframe). A point list + a curve sparkline; SET semantics. */}
          <Disclosure title="Keyframes" data-cut-layer-keyframes-toggle="" containerProps={{ 'data-cut-layer-keyframes-section': '' }}>
            <div className="tp-stack">
              <Select
                label="Change"
                data-cut-layer-kf-param
                value={kfParam}
                availability={lock}
                onChange={(v) => switchKfParam(v as LayerKfParam)}
                options={KF_PARAMS.map((p) => ({ value: p.value, label: p.label }))}
              />
              {/* Easing curve (one interp per track): changing it re-applies to the existing points. */}
              <Select
                label="Easing"
                data-cut-layer-kf-interp
                value={kfInterp}
                availability={lock}
                onChange={(v) => switchKfInterp(v as KfInterp)}
                options={KF_INTERPS.map((i) => ({ value: i.value, label: i.label }))}
              />

              {/* Curve sparkline of the current points (clip time → value). */}
              <KfCurve points={kfPoints} maxT={Math.max(1, place.timelineSpanMs)} lo={kfMeta.lo} hi={kfMeta.hi} />

              {place.timelineSpanMs > 0 && (
                <LayerSlider label="Time" attr="kf_time" value={kfTime} set={setKfTime} min={0} max={place.timelineSpanMs} step={10} fmt={seconds} availability={lock} />
              )}
              <LayerSlider label="Value" attr="kf_value" value={kfValue} set={setKfValue} min={kfMeta.lo} max={kfMeta.hi} step={0.01} fmt={(n) => (Number.isFinite(n) ? n.toFixed(2) : '')} availability={lock} />
              <div className="tp-row">
                <div className="tp-grow">
                  <Button block data-cut-layer-kf-add availability={lock} busy={busy === 'kf'} onClick={addKfPoint}>
                    {busy === 'kf' ? 'Saving…' : 'Set point'}
                  </Button>
                </div>
                <Button variant="quiet" data-cut-action="layer-kf-clear" data-cut-layer-kf-clear availability={effective(clearKeyframes)} onClick={clearKf}>
                  Clear
                </Button>
              </div>

              {/* The point list — each row removable. */}
              {kfPoints.length > 0 && (
                <div className="ly-points" data-cut-layer-kf-points="">
                  {kfPoints.map((p) => (
                    <div key={p.t_ms} className="ly-points__row">
                      <code className="tp-value">{(p.t_ms / 1000).toFixed(2)}s → {p.value.toFixed(2)}</code>
                      <IconButton
                        size="xs"
                        label={`Remove the point at ${(p.t_ms / 1000).toFixed(2)} s`}
                        icon={<Icon name="close" size={14} />}
                        data-cut-layer-kf-remove={p.t_ms}
                        availability={lock}
                        onClick={() => removeKfPoint(p.t_ms)}
                      />
                    </div>
                  ))}
                </div>
              )}
            </div>
          </Disclosure>

          {/* Stacking order — video track order IS the z-order. */}
          <Disclosure title="Stacking order" defaultOpen data-cut-layer-stack-toggle="" containerProps={{ 'data-cut-layer-stack-section': '' }}>
            <div className="tp-row">
              <div className="tp-grow">
                <Button block data-cut-action="layer-forward" data-cut-layer-forward icon={<Icon name="chevronUp" size={14} />} availability={effective(forward)} busy={busy === 'forward'} onClick={() => reorder(1)}>
                  Bring forward
                </Button>
              </div>
              <div className="tp-grow">
                <Button block data-cut-action="layer-back" data-cut-layer-back icon={<Icon name="chevronDown" size={14} />} availability={effective(back)} busy={busy === 'back'} onClick={() => reorder(-1)}>
                  Send back
                </Button>
              </div>
            </div>
          </Disclosure>
        </div>
      </AvailabilityGroup>

      <Button block data-cut-layer-add busy={busy === 'add'} onClick={addLayer}>
        Add video layer
      </Button>

      <p className="tp-note">The preview at the playhead shows the composed layered result.</p>

      {err && <Notice tone="error" live="assertive"><span data-cut-layer-error="">{err}</span></Notice>}
      {note && <Notice tone="success"><span data-cut-layer-note="">{note}</span></Notice>}
    </div>
  )
}
