// panels/Shape — the vector-shape drawer for edit.add_shape.
// Role: a right-side drawer (the Title/Matte drawer family) that drives ONE verb
// — edit.add_shape — to drop an annotation shape (rectangle / ellipse / line / arrow,
// + an optional callout label) on a top overlay track over a timed span. Makes
// the agent-only edit.add_shape a real user feature (callouts, arrows, boxes for
// tutorials/explainers).
//
// UX: position via a 3×3 PRESET grid (rectangle/ellipse) or three preset directions
// (line/arrow) — far friendlier than raw normalized coords; colors + stroke +
// the optional label are the style knobs. Fires the verb; the shape composites
// through the existing title-overlay pipeline + shows in the preview.
//
// Greying (WP15, wp15b): with no project the body is ONE sentence + [Open Projects] (group
// `shape-project`); Add shape greys with its reason when Out is not after In. Fields that belong
// to another kind (fill and label for a line) are simply not drawn.
//
// Callers: App.tsx (mounted when open). Deps: lib/client (verbs), the shared components.

import { useEffect, useState } from 'react'
import { Button, Checkbox, IconButton, Segmented } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { ColorField, NumberField, Select, TextField } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { callVerb, type Project } from '../../lib/client'
import { userVerbFailureMessage } from '../../lib/userActionFeedback'
import { closeThenOpenSurface } from '../toolpanel/openSurface'
import { emptyFor } from '../toolpanel/emptyFor'
import { failureSentence, NO_ANSWER } from '../toolpanel/toolText'
import '../toolpanel/toolpanel.css'
import './shape.css'

export interface ShapeDrawerProps {
  project: Project | null
  /** Live playhead (ms) — seeds the default span. */
  defaultInMs: number
  onClose: () => void
}

type ShapeKind = 'rect' | 'ellipse' | 'line' | 'arrow'
const SHAPE_LABELS: Record<ShapeKind, string> = { rect: 'Rectangle', ellipse: 'Ellipse', line: 'Line', arrow: 'Arrow' }
const SHAPE_KINDS: ShapeKind[] = ['rect', 'ellipse', 'line', 'arrow']
type Anim = 'fade' | 'slide_up' | 'slide_down' | 'slide_left' | 'slide_right' | 'pop' | 'none'
const ANIMS: Anim[] = ['fade', 'slide_up', 'slide_down', 'slide_left', 'slide_right', 'pop', 'none']
const animLabel = (anim: Anim): string => ({
  fade: 'Fade', slide_up: 'Slide up', slide_down: 'Slide down',
  slide_left: 'Slide left', slide_right: 'Slide right', pop: 'Pop', none: 'None',
})[anim]

function shapeFromInput(value: string, fallback: ShapeKind): ShapeKind {
  for (const option of SHAPE_KINDS) {
    if (option === value) return option
  }
  return fallback
}

function animFromInput(value: string, fallback: Anim): Anim {
  for (const option of ANIMS) {
    if (option === value) return option
  }
  return fallback
}

interface ShapeResult { shape_track: string; clip_id: string; shape: string; range_ms: [number, number] }

/** 3×3 box presets (rectangle/ellipse): {x,y,w,h} normalized, by position. */
const BOX_PRESETS: { id: string; label: string; glyph: string; x: number; y: number; w: number; h: number }[] = [
  { id: 'tl', label: 'Top left', glyph: '↖', x: 0.06, y: 0.08, w: 0.34, h: 0.22 },
  { id: 'tc', label: 'Top', glyph: '↑', x: 0.33, y: 0.08, w: 0.34, h: 0.22 },
  { id: 'tr', label: 'Top right', glyph: '↗', x: 0.60, y: 0.08, w: 0.34, h: 0.22 },
  { id: 'ml', label: 'Left', glyph: '←', x: 0.06, y: 0.39, w: 0.34, h: 0.22 },
  { id: 'mc', label: 'Center', glyph: '•', x: 0.30, y: 0.39, w: 0.40, h: 0.22 },
  { id: 'mr', label: 'Right', glyph: '→', x: 0.60, y: 0.39, w: 0.34, h: 0.22 },
  { id: 'bl', label: 'Bottom left', glyph: '↙', x: 0.06, y: 0.70, w: 0.34, h: 0.22 },
  { id: 'bc', label: 'Bottom', glyph: '↓', x: 0.33, y: 0.70, w: 0.34, h: 0.22 },
  { id: 'br', label: 'Bottom right', glyph: '↘', x: 0.60, y: 0.70, w: 0.34, h: 0.22 },
]
/** Line/arrow direction presets: start→end normalized points. */
const LINE_PRESETS: { id: string; label: string; x: number; y: number; x2: number; y2: number }[] = [
  { id: 'lr', label: 'Across', x: 0.15, y: 0.5, x2: 0.85, y2: 0.5 },
  { id: 'diag', label: 'Point down', x: 0.2, y: 0.25, x2: 0.7, y2: 0.7 },
  { id: 'up', label: 'Rise', x: 0.2, y: 0.8, x2: 0.8, y2: 0.3 },
]

export default function ShapeDrawer({ project, defaultInMs, onClose }: ShapeDrawerProps) {
  const [shape, setShape] = useState<ShapeKind>('rect')
  const [boxPreset, setBoxPreset] = useState('mc')
  const [linePreset, setLinePreset] = useState('diag')
  const [fillOn, setFillOn] = useState(true)
  const [fill, setFill] = useState('#3366FF')
  const [stroke, setStroke] = useState('#FFFFFF')
  const [strokePx, setStrokePx] = useState(6)
  const [text, setText] = useState('')
  const [color] = useState('#FFFFFF') // label color (white; matches the callout default)
  const [anim, setAnim] = useState<Anim>('fade')
  const [inS, setInS] = useState(Math.max(0, defaultInMs / 1000))
  const [outS, setOutS] = useState(Math.max(0, defaultInMs / 1000) + 3)
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<ShapeResult | null>(null)
  const [err, setErr] = useState<string | null>(null)

  const isBox = shape === 'rect' || shape === 'ellipse'
  // line/arrow render as a stroked path (+ arrowhead); a hairline <6px is invisible
  // at preview scale and the engine bumps it anyway, so these kinds enforce a 6px
  // minimum width. Boxes use `stroke` as a border and allow a thin 1px line.
  const strokeMin = isBox ? 1 : 6

  // Keep the displayed Width truthful: when the kind switches to line/arrow, lift a
  // sub-minimum width up to strokeMin so the number shown == the number sent (no
  // silent engine override). Box→line carrying a 1–5px border is the path that hit this.
  useEffect(() => {
    if (strokePx < strokeMin) setStrokePx(strokeMin)
  }, [strokeMin, strokePx])

  const inMs = Math.round(inS * 1000), outMs = Math.round(outS * 1000)
  const rangeValid = outMs > inMs
  const canFire = !!project && rangeValid

  const addAnswer = useControl('shape-apply', { 'drawers.shape-out-before-in': !!project && !rangeValid })

  const fire = async () => {
    if (!canFire || busy) return
    setBusy(true); setErr(null); setResult(null)
    try {
      const args: Record<string, unknown> = { shape, range_ms: [inMs, outMs], stroke, stroke_px: strokePx, animation: anim }
      if (isBox) {
        const p = BOX_PRESETS.find((b) => b.id === boxPreset)!
        args.x = p.x; args.y = p.y; args.w = p.w; args.h = p.h
        if (fillOn) args.fill = fill
        if (text.trim()) { args.text = text.trim(); args.color = color }
        if (shape === 'rect') args.radius_px = 16
      } else {
        const p = LINE_PRESETS.find((l) => l.id === linePreset)!
        args.x = p.x; args.y = p.y; args.x2 = p.x2; args.y2 = p.y2
        // line/arrow use `stroke` as the line color. Safety net only: the Width
        // input now enforces a 6px min (strokeMin) for these kinds, so this
        // sub-6 override is unreachable from the UI and never silently rewrites a
        // value the user can see. Kept to guard non-UI/programmatic callers.
        if (strokePx < 6) args.stroke_px = 8
      }
      const r = await callVerb('edit.add_shape', args as never)
      if (r.ok) { setResult(r.result as ShapeResult); document.dispatchEvent(new CustomEvent('cut:show-composed')) }
      else setErr(userVerbFailureMessage(r, failureSentence('shape')) ?? failureSentence('shape'))
    } catch { setErr(NO_ANSWER) }
    finally { setBusy(false) }
  }

  return (
    <Drawer
      title="Shape"
      description="Add a rectangle, ellipse, line, arrow, or labeled callout."
      data-cut-shape=""
      data-cut-shape-open="true"
      scrimProps={{ 'data-cut-shape-scrim': '' }}
      closeProps={{ 'data-cut-shape-close': '' }}
      onClose={onClose}
    >
      <AvailabilityGroup
        id="shape-project"
        conditions={{ 'project.none': !project }}
        blocked="replace"
        renderEmpty={emptyFor(() => closeThenOpenSurface('projects', onClose), 'no-content')}
      >
        <div className="tp-stack" data-cut-shape-form="">
          <Segmented
            label="Shape"
            value={shape}
            onChange={(v) => setShape(shapeFromInput(v, shape))}
            data-cut-shape-kind=""
            options={SHAPE_KINDS.map((k) => ({ value: k, label: SHAPE_LABELS[k], props: { 'data-cut-shape-kind-opt': k } }))}
          />

          {isBox ? (
            <div className="tp-field">
              <span className="tp-label">Position</span>
              <div className="shape-grid" role="group" aria-label="Position" data-cut-shape-box-presets="">
                {BOX_PRESETS.map((p) => (
                  <IconButton
                    key={p.id}
                    label={p.label}
                    glyph={p.glyph}
                    pressed={boxPreset === p.id}
                    data-cut-shape-box-preset={p.id}
                    onClick={() => setBoxPreset(p.id)}
                  />
                ))}
              </div>
            </div>
          ) : (
            <Segmented
              label="Direction"
              value={linePreset}
              onChange={setLinePreset}
              data-cut-shape-line-presets=""
              options={LINE_PRESETS.map((p) => ({ value: p.id, label: p.label, props: { 'data-cut-shape-line-preset': p.id } }))}
            />
          )}

          {isBox && (
            <div className="tp-row">
              <Checkbox label="Fill" data-cut-shape-fill-on checked={fillOn} onChange={(e) => setFillOn(e.target.checked)} />
              {fillOn && (
                <ColorField className="tp-grow" aria-label="Fill color" swatchLabel="Fill color" data-cut-shape-fill value={fill} onChange={setFill} />
              )}
            </div>
          )}
          <div className="tp-pair">
            <ColorField label={isBox ? 'Border' : 'Color'} swatchLabel={isBox ? 'Border color' : 'Line color'} data-cut-shape-stroke value={stroke} onChange={setStroke} />
            {/* min is strokeMin (6 for line/arrow, 1 for boxes) so the shown value always == the sent value. */}
            <NumberField label="Width" data-cut-shape-strokepx min={strokeMin} max={40} step={1} value={strokePx} onCommit={setStrokePx} onPreview={setStrokePx} />
          </div>

          {isBox && (
            <TextField prose label="Label (optional callout)" data-cut-shape-text placeholder="e.g. Look here" value={text} onChange={(e) => setText(e.target.value)} />
          )}

          <Select
            label="Animation"
            data-cut-shape-anim
            value={anim}
            onChange={(v) => setAnim(animFromInput(v, anim))}
            options={ANIMS.map((a) => ({ value: a, label: animLabel(a) }))}
          />

          <div className="tp-pair">
            <NumberField label="In (s)" data-cut-shape-in min={0} step={0.1} value={inS} onCommit={setInS} onPreview={setInS} />
            <NumberField label="Out (s)" data-cut-shape-out min={0} step={0.1} value={outS} invalid={!rangeValid} onCommit={setOutS} onPreview={setOutS} />
          </div>

          <Button
            variant="primary"
            block
            data-cut-action="shape-apply"
            data-cut-shape-apply
            availability={addAnswer}
            reasonPlace="inline"
            busy={busy}
            onClick={() => void fire()}
          >
            {busy ? 'Adding…' : 'Add shape'}
          </Button>
          {err && <Notice tone="error" live="assertive"><span data-cut-shape-error="">{err}</span></Notice>}
          {result && (
            <Notice tone="success">
              <span data-cut-shape-result="">
                <span data-cut-shape-result-kind="">Shape added on its own track.</span> Scrub to the span to see it in the composed preview.
              </span>
            </Notice>
          )}
        </div>
      </AvailabilityGroup>
    </Drawer>
  )
}
