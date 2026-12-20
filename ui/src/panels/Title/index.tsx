// panels/Title — the title drawer (0.5.0 UI for title.add).
// Role: a right-side drawer (the MusicBed/Environment drawer family) that drives
// ONE verb — title.add — to place a native motion-graphics title (resvg per
// frame → transparent overlay) on the top-most title track over a timed span.
//
// PLACEMENT: titles use a grouped preset picker rather than a single bare button
// because the variant
// space (lower-third vs intro card, …) needs a chooser. This drawer IS that
// picker: a topbar "Title" button opens it, the preset lives inside. Medium-
// frequency casual action → fast topbar reach, the choices one level in.
//
// Free placement previews the text and anchor. After title.add, the
// generated title .mov composites through the existing overlay
// pipeline, so a title TRACK appears on the timeline and the Preview poster
// shows the title at that time the moment op_applied lands. The drawer then
// shows a short receipt read straight from the verb result (the same facts).
// Relay-drivable is NOT claimed — title.add has no ui.* relay; this is one
// human client of a verb an agent calls directly.
//
// Greying: with no project the body is ONE sentence + [Open Projects] (group
// `title-project`); Add title greys with the first reason that holds (no text, then Out not after In).
// Each placement mode draws only its own fields. "Place anywhere" docks the drawer (no scrim) so the
// title ghost on the Preview can be dragged.
//
// Callers: App.tsx (mounted when open). Deps: lib/client (verbs), ds/ (shared components).

import { useEffect, useState } from 'react'
import { Button, Checkbox, Segmented } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { ColorField, NumberField, PositionPad, Select, TextField, type PadAnchor } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { callVerb, type Project } from '../../lib/client'
import { userVerbFailureMessage } from '../../lib/userActionFeedback'
import { closeThenOpenSurface } from '../toolpanel/openSurface'
import { emptyFor } from '../toolpanel/emptyFor'
import { failureSentence, NO_ANSWER } from '../toolpanel/toolText'
import { defaultFreeTitleSize, freeTitleStyle } from './freeStyle'
import '../toolpanel/toolpanel.css'

const clamp01 = (v: number) => Math.min(1, Math.max(0, v))
const round3 = (v: number) => Math.round(v * 1000) / 1000
/** 3×3 quick-anchor grid (normalized) — corners/edges/center at the 10/50/90 marks. */
const ANCHORS: (PadAnchor & { align: 'left' | 'center' | 'right' })[] = [
  { id: 'tl', label: 'Top left', x: 0.1, y: 0.12, align: 'left' }, { id: 'tc', label: 'Top center', x: 0.5, y: 0.12, align: 'center' }, { id: 'tr', label: 'Top right', x: 0.9, y: 0.12, align: 'right' },
  { id: 'ml', label: 'Middle left', x: 0.1, y: 0.5, align: 'left' }, { id: 'mc', label: 'Center', x: 0.5, y: 0.5, align: 'center' }, { id: 'mr', label: 'Middle right', x: 0.9, y: 0.5, align: 'right' },
  { id: 'bl', label: 'Bottom left', x: 0.1, y: 0.88, align: 'left' }, { id: 'bc', label: 'Bottom center', x: 0.5, y: 0.88, align: 'center' }, { id: 'br', label: 'Bottom right', x: 0.9, y: 0.88, align: 'right' },
]
type TitleAlign = (typeof ANCHORS)[number]['align']
const ALIGNS: { id: TitleAlign; label: string }[] = [
  { id: 'left', label: 'Left' }, { id: 'center', label: 'Center' }, { id: 'right', label: 'Right' },
]

function alignFromInput(value: string, fallback: TitleAlign): TitleAlign {
  for (const option of ALIGNS) {
    if (option.id === value) return option.id
  }
  return fallback
}

export interface TitleDrawerProps {
  project: Project | null
  /** The current playhead (ms) — seeds the default in-point. */
  defaultInMs: number
  onClose: () => void
}

/** title.add presets (schema enum). lower_third = bottom bar; title_card = big centered. */
const PRESETS = [
  { id: 'lower_third', label: 'Lower third (name/role bar)' },
  { id: 'title_card', label: 'Title card (big centered intro)' },
] as const
type Preset = (typeof PRESETS)[number]['id']

function presetFromInput(value: string, fallback: Preset): Preset {
  for (const option of PRESETS) {
    if (option.id === value) return option.id
  }
  return fallback
}

/** Animated-text TEMPLATES (schema enum) → friendly labels + which extra
 * params each look reads (accent color / an emphasis word). Mirrors the
 * title.templates catalog; the list verb can deepen this with descriptions. */
const TEMPLATES = [
  { id: 'typewriter', label: 'Typewriter — type-on reveal', accent: false, emphasis: false },
  { id: 'word_pop', label: 'Word pop — build word-by-word', accent: false, emphasis: false },
  { id: 'slide_stack', label: 'Slide stack — rows slide in', accent: false, emphasis: false },
  { id: 'kinetic_emphasis', label: 'Kinetic emphasis — highlight one word', accent: true, emphasis: true },
  { id: 'lower_third_reveal', label: 'Lower-third reveal — bar → name → title', accent: false, emphasis: false },
  { id: 'caption_karaoke', label: 'Karaoke caption — fill word-by-word', accent: true, emphasis: false },
] as const
type TemplateId = (typeof TEMPLATES)[number]['id']

function templateFromInput(value: string, fallback: TemplateId): TemplateId {
  for (const option of TEMPLATES) {
    if (option.id === value) return option.id
  }
  return fallback
}
/** Placement/look mode: a fixed preset position, an animated template, or free. */
type Mode = 'preset' | 'animated' | 'free'
const MODES: Mode[] = ['preset', 'animated', 'free']
const MODE_LABELS: Record<Mode, string> = { preset: 'Preset spot', animated: 'Animated reveal', free: 'Place anywhere' }

function modeFromInput(value: string, fallback: Mode): Mode {
  for (const option of MODES) {
    if (option === value) return option
  }
  return fallback
}

/** The verb result we surface as the post-fire receipt (title.add). */
interface TitleResult {
  title_track: string
  asset_id: string
  clip_id: string
  preset: string
  template?: string | null
  range_ms: [number, number]
}

const DEFAULT_DUR_S = 3 // a title card / lower-third reads for ~3s by default

export default function TitleDrawer({ project, defaultInMs, onClose }: TitleDrawerProps) {
  const [text, setText] = useState('')
  const [preset, setPreset] = useState<Preset>('lower_third')
  // Look mode: a fixed preset position, an animated template, or free
  // placement. The pad drags the anchor in free mode; the 3x3 grid snaps it.
  const [mode, setMode] = useState<Mode>('preset')
  // Animated-template controls: the template + its optional accent / word.
  const [template, setTemplate] = useState<TemplateId>('typewriter')
  const [accent, setAccent] = useState('#FFD24A')
  const [emphasis, setEmphasis] = useState('')
  const tplInfo = TEMPLATES.find((t) => t.id === template)
  const [posX, setPosX] = useState(0.5)
  const [posY, setPosY] = useState(0.85) // a lower-third-ish default
  const [align, setAlign] = useState<TitleAlign>('center')
  const [fontPx, setFontPx] = useState(() => defaultFreeTitleSize(project?.settings?.height ?? 1080))
  const [color, setColor] = useState('#FFFFFF')
  const [labelClipped, setLabelClipped] = useState(false)
  const [background, setBackground] = useState(true)
  // Times in SECONDS for the human; converted to ms for the verb. Default span =
  // [playhead, playhead+3s].
  const [inS, setInS] = useState<number>(Math.max(0, defaultInMs / 1000))
  const [outS, setOutS] = useState<number>(Math.max(0, defaultInMs / 1000) + DEFAULT_DUR_S)
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<TitleResult | null>(null)
  const [err, setErr] = useState<string | null>(null)

  // #193b: drag the title DIRECTLY on the Preview. While in "Place anywhere" mode we
  // broadcast the current placement; the Preview renders a draggable ghost of the title
  // on the frame and sends back normalized x/y as the user drags it. So the user places
  // the title on the actual picture, not just the abstract pad.
  useEffect(() => {
    if (mode !== 'free') {
      document.dispatchEvent(new CustomEvent('cut:title-place', { detail: { active: false } }))
      return
    }
    document.dispatchEvent(
      new CustomEvent('cut:title-place', {
        detail: { active: true, x: posX, y: posY, text: text.trim() || 'Title', align,
          ...freeTitleStyle(fontPx, color, background) },
      }),
    )
  }, [mode, posX, posY, text, align, fontPx, color, background])
  // Drop the ghost when the drawer closes.
  useEffect(() => {
    return () => {
      document.dispatchEvent(new CustomEvent('cut:title-place', { detail: { active: false } }))
    }
  }, [])
  // The Preview drags the ghost → update our position (drives the pad + the fired x/y).
  useEffect(() => {
    const onMove = (e: Event) => {
      const d = (e as CustomEvent).detail as { x?: number; y?: number }
      if (typeof d?.x === 'number') setPosX(clamp01(d.x))
      if (typeof d?.y === 'number') setPosY(clamp01(d.y))
    }
    const onNudge = (e: Event) => {
      const d = (e as CustomEvent).detail as { x?: number; y?: number }
      const dx = d?.x, dy = d?.y
      if (typeof dx === 'number' && Number.isFinite(dx))
        setPosX((x) => Math.round(clamp01(x + dx) * 1000) / 1000)
      if (typeof dy === 'number' && Number.isFinite(dy))
        setPosY((y) => Math.round(clamp01(y + dy) * 1000) / 1000)
    }
    const onClip = (e: Event) => setLabelClipped((e as CustomEvent).detail === true)
    document.addEventListener('cut:title-place-move', onMove)
    document.addEventListener('cut:title-place-nudge', onNudge)
    document.addEventListener('cut:title-place-clipped', onClip)
    return () => {
      document.removeEventListener('cut:title-place-move', onMove)
      document.removeEventListener('cut:title-place-nudge', onNudge)
      document.removeEventListener('cut:title-place-clipped', onClip)
    }
  }, [])

  const inMs = Math.round(inS * 1000)
  const outMs = Math.round(outS * 1000)
  const rangeValid = outMs > inMs
  const hasText = text.trim().length > 0
  const canFire = !!project && hasText && rangeValid

  // The first reason that holds, in written order (no text, then the span).
  const addAnswer = useControl('title-apply', {
    'drawers.title-no-text': !!project && !hasText,
    'drawers.title-out-before-in': !!project && !rangeValid,
  })

  const fire = async () => {
    if (!canFire || busy) return
    setBusy(true)
    setErr(null)
    setResult(null)
    try {
      const label = text.trim().slice(0, 40)
      // Args differ by mode: animated → a template (+ accent/emphasis where the
      // look uses them); free → x/y/align (engine: x+y present → free_title);
      // preset → the fixed preset position (default).
      const modeArgs =
        mode === 'free'
          ? { x: round3(posX), y: round3(posY), align, ...freeTitleStyle(fontPx, color, background) }
          : mode === 'animated'
            ? {
                template,
                ...(tplInfo?.accent ? { accent } : {}),
                ...(template === 'kinetic_emphasis' && emphasis.trim()
                  ? { emphasis: emphasis.trim() }
                  : {}),
              }
            : { preset }
      const rationale =
        mode === 'free'
          ? `user: free title "${label}" @ (${posX.toFixed(2)},${posY.toFixed(2)}) ${inS}s–${outS}s`
          : mode === 'animated'
            ? `user: ${template} title "${label}" ${inS}s–${outS}s`
            : `user: ${preset} "${label}" @ ${inS}s–${outS}s`
      const r = await callVerb('title.add', {
        text: text.trim(),
        range_ms: [inMs, outMs],
        ...modeArgs,
        rationale,
      })
      if (r.ok) {
        setResult(r.result as TitleResult)
        // Flip the Preview to COMPOSED so the title overlay is visible (the raw
        // proxy never shows overlays) — makes the receipt below true.
        document.dispatchEvent(new CustomEvent('cut:show-composed'))
      } else {
        setErr(userVerbFailureMessage(r, failureSentence('title')) ?? failureSentence('title'))
      }
    } catch {
      setErr(NO_ANSWER)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Drawer
      title="Title"
      description="Add an animated lower-third or intro card over a timed span."
      // In "Place anywhere" the user drags the title ghost on the Preview BEHIND this drawer, so the
      // drawer is docked (no scrim, the page stays usable). One element in every mode: the form keeps its state.
      modal={mode !== 'free'}
      data-cut-title=""
      data-cut-title-open="true"
      scrimProps={{ 'data-cut-title-scrim': '' }}
      closeProps={{ 'data-cut-title-close': '' }}
      onClose={onClose}
    >
      <AvailabilityGroup
        id="title-project"
        conditions={{ 'project.none': !project }}
        blocked="replace"
        renderEmpty={emptyFor(() => closeThenOpenSurface('projects', onClose), 'no-content')}
      >
        <div className="tp-stack">
          <TextField prose
            label="Text"
            data-cut-title-text
            data-autofocus=""
            placeholder="e.g. Jane Doe · Founder"
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Enter' && canFire) void fire() }}
          />

          {/* placement mode — preset position, animated reveal, or free drag */}
          <Segmented
            label="Placement"
            value={mode}
            onChange={(v) => setMode(modeFromInput(v, mode))}
            data-cut-title-placement-mode=""
            options={MODES.map((m) => ({ value: m, label: MODE_LABELS[m], props: { 'data-cut-title-mode': m } }))}
          />
          {mode !== 'free' && (
            <p className="tp-note" data-cut-title-place-hint="">
              To put the title anywhere on the picture, choose <strong>Place anywhere</strong>.
            </p>
          )}

          {mode === 'preset' ? (
            /* preset picker (the grouped chooser — the polished standard) */
            <Select
              label="Preset placement"
              data-cut-title-preset
              value={preset}
              onChange={(v) => setPreset(presetFromInput(v, preset))}
              options={PRESETS.map((p) => ({ value: p.id, label: p.label }))}
            />
          ) : mode === 'animated' ? (
            /* Animated-text template: a keyframed look + its params. */
            <div className="tp-section">
              <Select
                label="Style"
                data-cut-title-template
                value={template}
                onChange={(v) => setTemplate(templateFromInput(v, template))}
                options={TEMPLATES.map((t) => ({ value: t.id, label: t.label }))}
              />
              {/* accent color — only for looks that highlight a word */}
              {tplInfo?.accent && (
                <ColorField label="Accent" swatchLabel="Accent color" data-cut-title-accent value={accent} onChange={setAccent} />
              )}
              {/* emphasis word — only for kinetic_emphasis */}
              {tplInfo?.emphasis && (
                <TextField
                  label="Word to emphasize (optional)"
                  help="Left empty, the longest word is used."
                  data-cut-title-emphasis
                  placeholder="e.g. FREE"
                  value={emphasis}
                  onChange={(e) => setEmphasis(e.target.value)}
                />
              )}
              <p className="tp-note">
                For two-line lower-third reveals, separate the lines with <code>|</code> (name<code>|</code>role).
              </p>
            </div>
          ) : (
            /* free placement — drag the dot on the frame, or snap to a grid
               anchor; align sets the text's horizontal anchor at the point. */
            <div className="tp-section">
              <PositionPad
                label="Position"
                data-cut-action="title-pad"
                data-cut-title-pad
                x={posX}
                y={posY}
                onChange={(x, y) => { setPosX(x); setPosY(y) }}
                anchors={ANCHORS}
                onAnchor={(anchor) => {
                  const hit = ANCHORS.find((a) => a.id === anchor.id)
                  if (hit) setAlign(hit.align)
                }}
                dotContent={text.trim() || 'Title'}
              />
              <div className="tp-row">
                <span className="tp-note" data-cut-title-pos="">
                  Across {Math.round(posX * 100)} %, down {Math.round(posY * 100)} %
                </span>
              </div>
              {labelClipped && (
                <Notice tone="warning" live="polite" data-cut-title-edge-warning="">
                  Part of the preview label is hidden. Move the title inward or reduce the text size to keep it in view.
                </Notice>
              )}
              <Segmented
                label="Align"
                size="sm"
                value={align}
                onChange={(v) => setAlign(alignFromInput(v, align))}
                data-cut-title-align-group=""
                options={ALIGNS.map((a) => ({ value: a.id, label: a.label, props: { 'data-cut-title-align': a.id } }))}
              />
              <NumberField
                label="Text size"
                help="Long titles may shrink to fit the picture."
                data-cut-title-font-size
                value={fontPx}
                min={1}
                max={512}
                integer
                unit="px"
                onPreview={setFontPx}
                onCommit={setFontPx}
              />
              <ColorField
                label="Text color"
                swatchLabel="Title text color"
                data-cut-title-color
                value={color}
                onChange={setColor}
              />
              <Checkbox
                label="Dark background behind text"
                data-cut-title-background
                checked={background}
                onChange={(event) => setBackground(event.target.checked)}
              />
            </div>
          )}

          {/* in/out time (seconds) */}
          <div className="tp-pair">
            <NumberField label="In (s)" data-cut-title-in min={0} step={0.1} value={inS} onPreview={setInS} onCommit={setInS} />
            <NumberField label="Out (s)" data-cut-title-out min={0} step={0.1} value={outS} invalid={!rangeValid} onPreview={setOutS} onCommit={setOutS} />
          </div>

          <p className="tp-note">The title appears on its own top layer in the timeline and preview.</p>

          <Button
            variant="primary"
            block
            data-cut-action="title-apply"
            data-cut-title-apply
            availability={addAnswer}
            reasonPlace="inline"
            busy={busy}
            onClick={() => void fire()}
          >
            {busy ? 'Adding…' : 'Add title'}
          </Button>

          {err && <Notice tone="error" live="assertive"><span data-cut-title-error="">{err}</span></Notice>}

          {result && (
            <Notice tone="success">
              <span data-cut-title-result="">
                <span data-cut-title-result-preset={result.template || result.preset}>Title added on its own track.</span>
                {' '}Timeline: {(result.range_ms[0] / 1000).toFixed(1)} to {(result.range_ms[1] / 1000).toFixed(1)} s. Scrub to the span to view it.
              </span>
            </Notice>
          )}
        </div>
      </AvailabilityGroup>
    </Drawer>
  )
}
