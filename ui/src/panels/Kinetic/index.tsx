// panels/Kinetic — the kinetic-captions drawer (0.5.0 UI for captions.kinetic).
// Role: a right-side drawer (the MusicBed drawer family) that drives ONE verb —
// captions.kinetic — to animate caption lines or transcript words as a native
// title overlay.
//
// PLACEMENT: captions are a promoted, near-one-tap action, and here the transcript IS
// the caption source. So the launch point is a button in the TRANSCRIPT panel
// header, right beside "Generate captions" (it dispatches cut:open-kinetic).
// This is the highest-frequency casual caption action, in its natural home.
//
// THE OVERLAP (honest): captions.kinetic READS the cap1 static cues to animate
// them, so without intervention the static burn-in AND the animated overlay
// both render = doubled captions. The "Replace static captions" toggle (default
// ON) passes replace_static:true so the engine clears the animated cap1 cues —
// kinetic shows ALONE. Off = the agent's kinetic-over-static behavior.
//
// TRUST STORY: no preview here. Fires the verb; the kinetic overlay composites
// through the existing overlay pipeline (a title track appears; the preview
// shows it). Receipt = the verb result (cue_count, cleared_static). Relay NOT
// claimed — one human client of an agent-callable verb.
//
// Greying (WP15, wp15b): under the Timing choice, a missing source (no caption lines; no transcript on the
// timeline) is ONE sentence + [Open Transcript] in place of Position, Replace and Animate (group
// `kinetic-source`). While captions are being animated one line greys everything in place (group
// `kinetic-run`); Animate shows its own busy.
//
// Callers: App.tsx (mounted when open). Deps: lib/client, ds/ (shared components).

import { noTranscriptKind, noTranscriptSentence } from '../../lib/noTranscript'
import { useMemo, useState } from 'react'
import { Button, Checkbox, Segmented } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { Select } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { callVerb, type Project } from '../../lib/client'
import { userVerbFailureMessage } from '../../lib/userActionFeedback'
import { closeThenOpenSurface } from '../toolpanel/openSurface'
import { emptyFor } from '../toolpanel/emptyFor'
import { failureSentence, NO_ANSWER } from '../toolpanel/toolText'
import '../toolpanel/toolpanel.css'

export interface KineticDrawerProps {
  project: Project | null
  onClose: () => void
}

const POSITIONS = [
  { id: 'bottom', label: 'Bottom (subtitle)' },
  { id: 'center', label: 'Center' },
  { id: 'top', label: 'Top' },
] as const
type Position = (typeof POSITIONS)[number]['id']
type KineticMode = 'lines' | 'words'

function positionFromInput(value: string, fallback: Position): Position {
  for (const option of POSITIONS) {
    if (option.id === value) return option.id
  }
  return fallback
}

/** The verb result we surface as the post-fire receipt (captions.kinetic). */
interface KineticResult {
  title_track: string
  asset_id: string
  clip_id: string
  cue_count: number
  range_ms: [number, number]
  cleared_static: number
}

function rangeMsFrom(v: unknown): [number, number] | null {
  if (!Array.isArray(v) || v.length !== 2 || typeof v[0] !== 'number' || typeof v[1] !== 'number') return null
  return [v[0], v[1]]
}

function stringField(v: object, name: string): string | null {
  const value = Reflect.get(v, name)
  return typeof value === 'string' ? value : null
}

function numberField(v: object, name: string): number | null {
  const value = Reflect.get(v, name)
  return typeof value === 'number' ? value : null
}

function kineticResultFrom(v: unknown): KineticResult | null {
  if (v === null || typeof v !== 'object') return null
  const titleTrack = stringField(v, 'title_track')
  const assetId = stringField(v, 'asset_id')
  const clipId = stringField(v, 'clip_id')
  const cueCount = numberField(v, 'cue_count')
  const rangeMs = rangeMsFrom(Reflect.get(v, 'range_ms'))
  const clearedStatic = numberField(v, 'cleared_static')
  if (!titleTrack || !assetId || !clipId || cueCount == null || !rangeMs || clearedStatic == null) return null
  return {
    title_track: titleTrack,
    asset_id: assetId,
    clip_id: clipId,
    cue_count: cueCount,
    range_ms: rangeMs,
    cleared_static: clearedStatic,
  }
}

/** Count static caption cues across ALL caption-kind tracks (the line cues
 *  kinetic animates). Detect by `kind === 'caption'`, NOT a literal `cap1` id: a caption
 *  track created with any other id still holds animatable cues, and keying on the
 *  hardcoded `cap1` id falsely reported "No captions" and hid the Animate button
 *  (caption-track regression). The engine may treat `cap1` as the first caption track, but detection
 *  here is kind-based so every caption track counts. Returns null when the project
 *  has no caption track at all (drives the "generate captions first" empty state);
 *  otherwise the total cue count across caption tracks. */
function captionCueCount(project: Project | null): number | null {
  if (!project) return null
  const capTracks = project.tracks.filter((t) => t.kind === 'caption')
  if (capTracks.length === 0) return null
  return capTracks.reduce((n, t) => n + t.clips.filter((c) => 'text' in c).length, 0)
}

/** Word mode reads the EDL-mapped transcript, so an unused transcribed asset is
 * not enough: at least one timeline media clip must reference that asset. */
function hasTimelineTranscript(project: Project | null): boolean {
  if (!project) return false
  return project.tracks.some((track) => (
    (track.kind === 'video' || track.kind === 'audio')
      && track.clips.some((clip) => (
        'asset' in clip && Boolean(project.assets[clip.asset]?.transcript)
      ))
  ))
}

interface KineticFormProps {
  mode: KineticMode
  chooseMode: (next: KineticMode) => void
  position: Position
  setPosition: (p: Position) => void
  replaceStatic: boolean
  setReplaceStatic: (on: boolean) => void
  cueCount: number | null
  hasCaptions: boolean
  wordTranscriptReady: boolean
  busy: boolean
  fire: () => void
  err: string | null
  result: KineticResult | null
  onClose: () => void
}

/** The form. It lives in its own component so that every control reads the answer of the greyed group around it. */
function KineticForm({
  mode, chooseMode, position, setPosition, replaceStatic, setReplaceStatic, cueCount, hasCaptions, wordTranscriptReady, busy, fire, err, result, onClose,
}: KineticFormProps) {
  // The answer of the running group (greyed while captions are animated), ready otherwise.
  const shared = useControl('kinetic-controls')
  const greyed = shared.state === 'ready' ? undefined : shared
  const ready = mode === 'lines' ? hasCaptions : wordTranscriptReady
  return (
    <div className="tp-stack">
      <Segmented
        label="Timing"
        mode="toggle"
        value={mode}
        onChange={(v) => chooseMode(v === 'words' ? 'words' : 'lines')}
        data-cut-kinetic-mode={mode}
        options={[
          { value: 'lines', label: 'Lines', availability: greyed, props: { 'data-cut-kinetic-mode-lines': '' } },
          { value: 'words', label: 'One word at a time', availability: greyed, props: { 'data-cut-kinetic-mode-words': '' } },
        ]}
      />

      <AvailabilityGroup
        id="kinetic-source"
        conditions={{
          'drawers.kinetic-no-captions': mode === 'lines' && !hasCaptions,
          'transcript.none': mode === 'words' && !wordTranscriptReady,
        }}
        blocked="replace"
        renderEmpty={emptyFor(() => closeThenOpenSurface('transcript', onClose), 'no-content')}
      >
        <div className="tp-stack">
          {mode === 'lines' ? (
            <p className="tp-note" data-cut-kinetic-cuecount="">
              {cueCount} caption line{cueCount === 1 ? '' : 's'} ready to animate.
            </p>
          ) : (
            <p className="tp-note" data-cut-kinetic-word-ready="">
              Timeline transcript ready for word timing.
            </p>
          )}

          {/* position */}
          <Select
            label="Position"
            data-cut-kinetic-position
            value={position}
            availability={greyed}
            onChange={(v) => setPosition(positionFromInput(v, position))}
            options={POSITIONS.map((p) => ({ value: p.id, label: p.label }))}
          />

          {/* replace static — the overlap fix, default ON */}
          <div data-cut-kinetic-replace-toggle="">
            <Checkbox
              label="Replace the plain captions"
              data-cut-kinetic-replace
              checked={replaceStatic}
              availability={greyed}
              onChange={(e) => setReplaceStatic(e.target.checked)}
            />
          </div>
          <p className="tp-note">
            {replaceStatic
              ? 'The plain captions are removed, so only the animated ones show (recommended).'
              : 'The plain captions stay and the animated ones show on top of them.'}
          </p>

          <Button
            variant="primary"
            block
            data-cut-action="kinetic-apply"
            data-cut-kinetic-apply
            availability={greyed}
            busy={busy}
            onClick={fire}
          >
            {busy ? 'Animating…' : 'Animate captions'}
          </Button>
        </div>
      </AvailabilityGroup>

      {ready && err && <Notice tone="error" live="assertive"><span data-cut-kinetic-error="">{err}</span></Notice>}
      {ready && result && (
        <Notice tone="success">
          <span data-cut-kinetic-result="">
            Animated captions added. <span data-cut-kinetic-result-cues={result.cue_count}>{result.cue_count} {mode === 'words' ? 'words' : 'lines'} animated.</span>{' '}
            <span data-cut-kinetic-result-cleared={result.cleared_static}>{result.cleared_static} plain captions removed.</span>{' '}
            {(result.range_ms[0] / 1000).toFixed(1)} to {(result.range_ms[1] / 1000).toFixed(1)} s. Scrub to watch them animate.
          </span>
        </Notice>
      )}
    </div>
  )
}

export default function KineticDrawer({ project, onClose }: KineticDrawerProps) {
  const cueCount = useMemo(() => captionCueCount(project), [project])
  const wordTranscriptReady = useMemo(() => hasTimelineTranscript(project), [project])
  const [mode, setMode] = useState<KineticMode>('lines')
  const [position, setPosition] = useState<Position>('bottom')
  const [replaceStatic, setReplaceStatic] = useState(true)
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<KineticResult | null>(null)
  const [err, setErr] = useState<string | null>(null)

  // Line mode needs caption cues; word mode reads a transcript through the EDL.
  const hasCaptions = cueCount !== null && cueCount > 0
  const ready = mode === 'lines' ? hasCaptions : wordTranscriptReady

  const chooseMode = (next: KineticMode) => {
    if (busy) return
    setMode(next)
    setErr(null)
    setResult(null)
  }

  const fire = async () => {
    if (!ready || busy) return
    setBusy(true)
    setErr(null)
    setResult(null)
    try {
      const r = await callVerb('captions.kinetic', {
        position,
        replace_static: replaceStatic,
        per_word: mode === 'words',
        rationale: `user: kinetic captions (${mode === 'words' ? 'one word at a time' : 'lines'}, ${position}${replaceStatic ? ', replace static' : ''})`,
      })
      const result = r.ok ? kineticResultFrom(r.result) : null
      if (result) {
        setResult(result)
        // Flip the Preview to COMPOSED so the kinetic overlay is visible (the raw
        // proxy never shows overlays) — makes the receipt below true.
        document.dispatchEvent(new CustomEvent('cut:show-composed'))
      } else {
        const missing = noTranscriptKind(r.error)
        setErr(
          missing
            ? noTranscriptSentence(missing)
            : (userVerbFailureMessage(r, failureSentence('captions')) ?? failureSentence('captions')),
        )
      }
    } catch {
      setErr(NO_ANSWER)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Drawer
      title="Kinetic captions"
      description="Animate caption lines or word-timed transcript text in sync with speech."
      data-cut-kinetic=""
      data-cut-kinetic-open="true"
      scrimProps={{ 'data-cut-kinetic-scrim': '' }}
      closeProps={{ 'data-cut-kinetic-close': '' }}
      onClose={onClose}
    >
      <AvailabilityGroup id="kinetic-run" conditions={{ 'drawers.kinetic-running': busy }} blocked="grey">
        <KineticForm
          mode={mode}
          chooseMode={chooseMode}
          position={position}
          setPosition={setPosition}
          replaceStatic={replaceStatic}
          setReplaceStatic={setReplaceStatic}
          cueCount={cueCount}
          hasCaptions={hasCaptions}
          wordTranscriptReady={wordTranscriptReady}
          busy={busy}
          fire={() => void fire()}
          err={err}
          result={result}
          onClose={onClose}
        />
      </AvailabilityGroup>
    </Drawer>
  )
}
