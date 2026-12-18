// panels/Grade — the color-grade drawer (0.5.0 UI for edit.grade).
// Role: a right-side drawer (the MusicBed drawer family) that drives ONE verb —
// edit.grade — to apply a parametric color grade (ffmpeg eq + white balance +
// optional .cube LUT) to the SELECTED media clip.
//
// PLACEMENT: color grading is contextual to the selected clip and is a lower-
// frequency action than basic timeline editing, so it is not a permanent top-level button.
// So the launch point is a "Grade" button on the timeline toolbar that ENABLES
// only when a media clip is selected (beside the Speed control — same shape of
// "edit the selected clip" action). It opens this drawer for that clip.
//
// LIVE EDITOR, not just a setter: the drawer SEEDS its sliders from the clip's
// current grade (clip.grade in the project snapshot), so re-opening shows where
// the clip is and edits from there. Identity values clear the grade (the engine
// stores None). A "Reset to neutral" fires an all-identity grade.
//
// TRUST STORY: no live preview in the drawer. Fires the verb; the Preview poster
// (cache-busted by headOpId on op_applied) shows the ACTUALLY graded frame at
// the playhead. Receipt = the verb result (old_grade → grade). The receipt
// PERSISTS across project snapshot refreshes of the SAME clip (the apply itself
// triggers one — clearing it there made the receipt vanish moments after apply)
// and clears only when the selection moves to
// a different clip, the drawer unmounts, or a new apply replaces it. Relay NOT
// claimed. Sliders step 0.01 so grades applied by the agent API at fine
// precision stay reproducible/tunable from the UI (0.05 locked them out).
//
// Greying: with no video clip selected (or an audio / title clip) the body is ONE sentence
// (group `grade-clip`); a clip on a locked track shows one line with [Unlock track] and greys the form in
// place (group `grade-edit`). The browser build has no .cube picker: that button is not drawn (0.6.120).
//
// Callers: App.tsx (mounted when open, with the selected clip id). Deps:
// lib/client, ds/ (shared components).

import { useEffect, useId, useMemo, useState } from 'react'
import { Availability, availabilitySentence, useAvailability } from '../../lib/availability'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Button, Checkbox } from '../../ds/controls'
import { Slider } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { callVerb, type ClipGrade, type Project } from '../../lib/client'
import { useTimeDisplay } from '../../lib/timedisplay'
import { formatClock, layoutTrack } from '../Timeline/layout'
import { pickCube } from '../../lib/tauri'
import { emptyFor } from '../toolpanel/emptyFor'
import { failureSentence, findVideoClip, NO_ANSWER, unlockTrack } from '../toolpanel/toolText'
import '../toolpanel/toolpanel.css'
import './grade.css'

export interface GradeDrawerProps {
  project: Project | null
  /** The clip to grade (App passes selectedClipIds[0]). */
  clipId: string | null
  playheadMs?: number
}

/** edit.grade result. grade is null when an identity grade cleared it. */
interface GradeResult {
  clip: string
  grade: ClipGrade | null
  old_grade: ClipGrade | null
}

/** Identity grade (matches cut-core defaults: 1/0/1/1, no temp/lut). */
const NEUTRAL = { contrast: 1, brightness: 0, saturation: 1, gamma: 1 }

/** A single grade slider (label + live value + slider). Module scope keeps the slider's identity stable
 *  across renders, so a drag runs to completion (a component defined inside GradeDrawer is remounted on
 *  every change and freezes the drag). 2-decimal display matches the 0.01 step; programmatic consumers read
 *  the value numerically (parseFloat), so fixed formatting stays compatible. */
function GradeSlider({ label, attr, value, set, min, max, step, format, availability }: {
  label: string; attr: string; value: number; set: (n: number) => void; min: number; max: number; step: number
  format?: (n: number) => string
  availability?: ReturnType<typeof useControl>
}) {
  // The shared slider also asks for the text of a second thumb that a single slider does not have (undefined): tolerate it.
  const fmt = format ?? ((n: number) => (Number.isFinite(n) ? n.toFixed(2) : ''))
  return (
    <div className="tp-field">
      <span className="tp-label">
        {label} <span className="tp-value" data-cut-grade-val={attr}>{fmt(value)}</span>
      </span>
      <Slider
        aria-label={label}
        data-cut-grade-input={attr}
        min={min}
        max={max}
        step={step}
        value={value}
        formatValue={fmt}
        availability={availability}
        onChange={set}
      />
    </div>
  )
}

export default function GradeDrawer({ project, clipId, playheadMs }: GradeDrawerProps) {
  const { place, span } = useMemo(() => {
    const place = findVideoClip(project, clipId)
    const track = project?.tracks.find(t => t.id === place.trackId)
    const span = track && layoutTrack(track).find(item => item.id === clipId)
    return { place, span }
  }, [project, clipId])
  const mode = useTimeDisplay()
  const start = span && formatClock(span.startMs, project?.settings?.fps ?? 30, mode)
  const outside = span && playheadMs != null && (playheadMs < span.startMs || playheadMs >= span.startMs + span.durMs)
  const target = [place.fileName, start && `at ${start}`].filter(Boolean).join(' ')
  const resetHint = `Reset affects only the selected clip${target ? ` (${target})` : ''}.${outside ? ' The playhead is outside this clip.' : ''}`
  return (
    <section className="gr-embed" data-cut-grade data-cut-grade-open="true" data-cut-grade-embed aria-label="Color grade">
      <div className="tp-stack gr-body">
        <AvailabilityGroup id="grade-clip" conditions={{ 'selection.no-video-clip': !place.found }} blocked="replace" renderEmpty={emptyFor()}>
          <AvailabilityGroup
            id="grade-edit"
            conditions={{ 'track.locked': place.locked }}
            blocked="grey"
            onNext={() => void unlockTrack(place.trackId)}
          >
            <GradeForm grade={span?.grade ?? null} clipId={clipId} fileName={place.fileName} resetHint={resetHint} />
          </AvailabilityGroup>
        </AvailabilityGroup>
      </div>
    </section>
  )
}

function GradeForm({ grade, clipId, fileName, resetHint }: {
  grade: ClipGrade | null; clipId: string | null; fileName: string | null; resetHint: string
}) {
  const resetHintId = useId()
  const shared = useControl('grade-controls')
  const greyed = shared.state === 'ready' ? undefined : shared
  const gradeSeedKey = [
    clipId ?? '',
    grade?.contrast ?? NEUTRAL.contrast,
    grade?.brightness ?? NEUTRAL.brightness,
    grade?.saturation ?? NEUTRAL.saturation,
    grade?.gamma ?? NEUTRAL.gamma,
    grade?.temperature_k ?? '',
    grade?.lut ?? '',
  ].join('|')
  const lutAvailability = useAvailability('shell.desktop')

  // Seed from the clip's current grade (or neutral). temperature is opt-in.
  const [contrast, setContrast] = useState(grade?.contrast ?? NEUTRAL.contrast)
  const [brightness, setBrightness] = useState(grade?.brightness ?? NEUTRAL.brightness)
  const [saturation, setSaturation] = useState(grade?.saturation ?? NEUTRAL.saturation)
  const [gamma, setGamma] = useState(grade?.gamma ?? NEUTRAL.gamma)
  const [tempOn, setTempOn] = useState(grade?.temperature_k != null)
  const [tempK, setTempK] = useState<number>(grade?.temperature_k ?? 6500)
  const [lut, setLut] = useState<string>(grade?.lut ?? '')
  const [busy, setBusy] = useState<'apply' | 'reset' | null>(null)
  const [result, setResult] = useState<GradeResult | null>(null)
  const [err, setErr] = useState<string | null>(null)

  // The right rail keeps this component mounted while selection changes. Keep
  // local editor state aligned with the newly selected clip's stored grade.
  // SLIDERS ONLY: the apply receipt is deliberately NOT cleared here. Applying
  // a grade triggers a snapshot refresh whose snapshot carries the new grade,
  // so gradeSeedKey changes and this effect re-runs for the SAME clip —
  // clearing `result` here wipes the receipt moments after every apply. Receipt
  // lifecycle lives in the
  // [clipId]-keyed effect below.
  useEffect(() => {
    setContrast(grade?.contrast ?? NEUTRAL.contrast)
    setBrightness(grade?.brightness ?? NEUTRAL.brightness)
    setSaturation(grade?.saturation ?? NEUTRAL.saturation)
    setGamma(grade?.gamma ?? NEUTRAL.gamma)
    setTempOn(grade?.temperature_k != null)
    setTempK(grade?.temperature_k ?? 6500)
    setLut(grade?.lut ?? '')
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [gradeSeedKey])

  // Receipt lifecycle: the receipt (and any error) belongs to the clip it was
  // earned on. Clear ONLY when the SELECTED CLIP changes — same-clip snapshot
  // refreshes (including the one our own apply triggers) keep it visible.
  // The other exit paths need no handling here: closing the drawer unmounts
  // this component (state discarded) and fire() clears/replaces the receipt at
  // the start of the next apply.
  useEffect(() => {
    setResult(null)
    setErr(null)
  }, [clipId])

  /** The grade values fire() sends. Defaults to the live slider state; reset()
   *  passes an explicit identity set so the verb call doesn't race the async
   *  setState below (state updates aren't visible until the next render). */
  type GradeVals = { contrast: number; brightness: number; saturation: number; gamma: number; tempOn: boolean; tempK: number; lut: string }

  const fire = async (kind: 'apply' | 'reset', override?: GradeVals) => {
    if (!clipId || busy) return
    const v: GradeVals = override ?? { contrast, brightness, saturation, gamma, tempOn, tempK, lut }
    setBusy(kind)
    setErr(null)
    setResult(null)
    try {
      const r = await callVerb('edit.grade', {
        clip: clipId,
        contrast: v.contrast,
        brightness: v.brightness,
        saturation: v.saturation,
        gamma: v.gamma,
        ...(v.tempOn ? { temperature_k: Math.round(v.tempK) } : {}),
        ...(v.lut.trim() ? { lut: v.lut.trim() } : {}),
        rationale: override ? 'user: reset grade to neutral' : 'user: color grade',
      })
      if (r.ok) {
        setResult(r.result as GradeResult)
        // Flip the Preview to COMPOSED so the graded frame is actually visible
        // (the raw proxy never shows a grade) — makes the receipt below true.
        document.dispatchEvent(new CustomEvent('cut:show-composed'))
      } else {
        setErr(failureSentence('grade'))
      }
    } catch {
      setErr(NO_ANSWER)
    } finally {
      setBusy(null)
    }
  }

  /** Open the native .cube picker (desktop only). Absolute LUT paths are never
   *  user-editable: the picker owns selection and the engine still validates the
   *  chosen file before applying it. */
  const pickLut = async () => {
    if (lutAvailability.state === 'absent') {
      setErr(availabilitySentence('shell.desktop'))
      return
    }
    const p = await pickCube()
    if (p) setLut(p)
  }

  /** "Reset to neutral" — resets the sliders AND fires an all-identity edit.grade
   *  so the clip is actually neutralized (temp off + lut cleared → the engine
   *  stores None), matching the button's "neutral" promise. Reuses fire() with
   *  explicit identity values to avoid the async-setState race. */
  const reset = () => {
    if (busy) return
    setContrast(NEUTRAL.contrast)
    setBrightness(NEUTRAL.brightness)
    setSaturation(NEUTRAL.saturation)
    setGamma(NEUTRAL.gamma)
    setTempOn(false)
    setLut('')
    void fire('reset', {
      contrast: NEUTRAL.contrast,
      brightness: NEUTRAL.brightness,
      saturation: NEUTRAL.saturation,
      gamma: NEUTRAL.gamma,
      tempOn: false,
      tempK,
      lut: '',
    })
  }

  return (
    <>
      <p className="tp-note" data-cut-grade-clip>Grading {fileName ?? 'this clip'}.</p>

      {/* 0.01 step: grades the agent applies via the API at fine precision must stay
          reproducible/tunable from these sliders (0.05 quantization would lock them out).
          Temperature below keeps its designed 100 K step: Kelvin scale, engine rounds to an integer. */}
      <GradeSlider label="Contrast" attr="contrast" value={contrast} set={setContrast} min={0} max={2} step={0.01} availability={greyed} />
      <GradeSlider label="Brightness" attr="brightness" value={brightness} set={setBrightness} min={-1} max={1} step={0.01} availability={greyed} />
      <GradeSlider label="Saturation" attr="saturation" value={saturation} set={setSaturation} min={0} max={2} step={0.01} availability={greyed} />
      <GradeSlider label="Gamma" attr="gamma" value={gamma} set={setGamma} min={0.1} max={3} step={0.01} availability={greyed} />

      {/* white balance — opt-in */}
      <div data-cut-grade-temp-toggle>
        <Checkbox
          label="White balance"
          data-cut-grade-temp-on
          checked={tempOn}
          availability={greyed}
          onChange={(e) => setTempOn(e.target.checked)}
        />
      </div>
      {tempOn && (
        <GradeSlider
          label="Temperature"
          attr="temperature_k"
          value={tempK}
          set={setTempK}
          min={2000}
          max={12000}
          step={100}
          format={(n) => (Number.isFinite(n) ? `${Math.round(n)} K` : '')}
          availability={greyed}
        />
      )}

      {/* LUT (.cube): selection is native-picker only. The absolute path
          remains internal; users see only the chosen file name. */}
      <div className="tp-field">
        <span className="tp-label">Color look (.cube file)</span>
        <div className="tp-row">
          <Availability rule="shell.desktop">
            <Button
              size="sm"
              data-cut-action="grade-lut-pick"
              data-cut-grade-lut-pick
              availability={greyed}
              onClick={() => void pickLut()}
            >
              {lut ? 'Change file…' : 'Choose file…'}
            </Button>
          </Availability>
          <span className="tp-value gr-chip" data-cut-grade-lut-picked>
            {lut ? lut.split(/[\\/]/).pop() : 'No file chosen'}
          </span>
        </div>
        <p className="tp-note">{lutAvailability.state === 'absent'
          ? 'Open the desktop app to choose a .cube file.'
          : 'Optional color look from a .cube file. Apply puts it on the clip.'}</p>
      </div>

      <p className="tp-note" id={resetHintId} data-cut-grade-reset-target>{resetHint}</p>
      <div className="tp-row">
        <div className="tp-grow">
          <Button
            variant="primary"
            block
            data-cut-action="grade-apply"
            data-cut-grade-apply
            availability={greyed}
            busy={busy === 'apply'}
            onClick={() => void fire('apply')}
          >
            {busy === 'apply' ? 'Grading…' : 'Apply grade'}
          </Button>
        </div>
        <Button
          variant="quiet"
          data-cut-action="grade-reset"
          data-cut-grade-reset
          aria-describedby={resetHintId}
          availability={greyed}
          busy={busy === 'reset'}
          onClick={reset}
        >
          Reset to neutral
        </Button>
      </div>

      {err && <Notice tone="error" live="assertive"><span data-cut-grade-error>{err}</span></Notice>}

      {result && (
        <Notice tone="success">
          <span data-cut-grade-result>
            {result.grade ? 'Grade applied.' : 'Grade cleared.'} Scrub the preview over this clip to see it.
          </span>
        </Notice>
      )}
    </>
  )
}
