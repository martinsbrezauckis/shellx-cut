// panels/MusicBed — the music-bed drawer.
// Role: a small settings DRAWER (the Environment-drawer family pattern) that
// drives ONE verb — audio.add_music. The user picks an already-imported audio
// asset, sets the bed gain, toggles auto-duck + its depth, and fires the verb;
// the engine places the bed on a dedicated track, auto-ducks it under the base
// track's speech (windowed gain RECORDED on the op), and surfaces beat markers
// from the bed's perception beat grid.
//
// The UI renders confirmed truth: the
// duck windows and beat markers this verb produces are RECORDED-ON-OP facts —
// the timeline already renders them verbatim (DuckStrip dimmed spans on the
// music lane + beat markers on the ruler) the moment op_applied lands. This
// drawer does NOT recompute or preview them; it fires the verb and POINTS at
// where the recorded result appears, then closes. After firing, it shows a
// short receipt of what the op recorded (ducked windows + beats marked) read
// straight from the verb's result — the same numbers the timeline draws.
//
// Placement decision: the grid is fixed at 4 panels + bars.
// Like the environment surfaces, this is a drawer launched from a top-bar button
// and relay-drivable is NOT claimed (audio.add_music has no ui.* relay; the
// drawer is a human convenience over a verb an agent calls directly). The
// verb is the contract; this is one client of it.
//
// Callers: App.tsx (mounted when open). Deps: lib/client (verbs); draws in the
// shared Drawer (ds/overlays) — no bespoke .mb-* CSS.

import { useEffect, useMemo, useState } from 'react'
import { callVerb, type Project } from '../../lib/client'
import { Button } from '../../ds/controls'
import { Checkbox } from '../../ds/controls'
import { Select, Slider } from '../../ds/inputs'
import { Drawer } from '../../ds/overlays'
import { EmptyState, Notice } from '../../ds/feedback'
import { AvailabilityGroup } from '../../lib/availability'
import { mediaBasename } from '../../lib/mediaPath'
import { humanFailureMessage } from '../../lib/userActionFeedback'
import { stepFor } from '../drawers/StartState'
import '../drawers/drawers.css'

export interface MusicBedProps {
  project: Project | null
  onClose: () => void
}

/** The verb result we surface as the post-fire receipt (audio.add_music). */
interface AddMusicResult {
  track_id: string
  bed_clip: string
  bed_gain_db: number
  bed_duration_ms: number
  ducked_windows: number
  beats_marked: number
  created_track: boolean
}

/** An audio asset offered as a bed candidate: id + a short label. The probe
 * (media.probe result, stored on the asset) tells us kind=audio OR kind=video
 * with audio. We offer audio-kind assets (a music file imported for the bed);
 * video assets are the footage, not a bed. */
interface BedCandidate {
  id: string
  label: string
  kind: string
}

function bedCandidates(project: Project | null): BedCandidate[] {
  if (!project) return []
  const out: BedCandidate[] = []
  for (const [id, asset] of Object.entries(project.assets ?? {})) {
    const probe = asset.probe as { kind?: string } | undefined
    const kind = probe?.kind ?? 'unknown'
    // Only audio-kind assets are bed material (a music/loop file). Video and
    // image assets are footage/stills — not a music bed.
    if (kind !== 'audio') continue
    // Label = the file basename (path tail), falling back to the asset id.
    const base = asset.path ? mediaBasename(asset.path) || id : id
    out.push({ id, label: base, kind })
  }
  return out
}

const BED_GAIN_DEFAULT = -18 // the bed sits clearly under the VO (verb default)
const DUCK_DB_DEFAULT = -15 // reduction inside speech windows (verb default)

export default function MusicBed({ project, onClose }: MusicBedProps) {
  const candidates = useMemo(() => bedCandidates(project), [project])
  const [assetId, setAssetId] = useState<string>('')
  const [bedGain, setBedGain] = useState<number>(BED_GAIN_DEFAULT)
  const [duckOn, setDuckOn] = useState<boolean>(true)
  const [duckDb, setDuckDb] = useState<number>(DUCK_DB_DEFAULT)
  const [beatMarkers, setBeatMarkers] = useState<boolean>(true)
  const [busy, setBusy] = useState(false)
  const [muteBusy, setMuteBusy] = useState(false)
  const [result, setResult] = useState<AddMusicResult | null>(null)
  const [err, setErr] = useState<string | null>(null)

  // N1 "mute original audio": the original footage audio lives on the base
  // audio track (auto-place puts it on the first audio track, `a1t`). This is a
  // convenience copy of the track mute operation, so it uses the persisted
  // muted flag and preserves any dialed-in gain level.
  const baseAudio = useMemo(
    () => (project?.tracks ?? []).find((t) => t.kind === 'audio'),
    [project],
  )
  const originalMuted = baseAudio?.muted === true
  const toggleOriginalMute = async () => {
    if (muteBusy || !baseAudio) return
    setMuteBusy(true)
    setErr(null)
    try {
      const r = await callVerb('edit.mute', {
        track: baseAudio.id,
        on: !originalMuted,
        rationale: originalMuted ? 'unmute original audio' : 'mute original audio under the music bed',
      })
      if (!r.ok) setErr(humanFailureMessage(r.error, 'The original audio could not be changed. Try again.'))
    } catch {
      setErr('Cut did not answer. Try again.')
    } finally {
      setMuteBusy(false)
    }
  }

  // Default-select the first candidate when the list arrives.
  useEffect(() => {
    if (!assetId && candidates.length) setAssetId(candidates[0].id)
  }, [candidates, assetId])

  // Esc closes (family convention).

  const fire = async () => {
    if (!assetId) return
    setBusy(true)
    setErr(null)
    setResult(null)
    try {
      const r = await callVerb('audio.add_music', {
        asset: assetId,
        bed_gain_db: bedGain,
        // duck:false skips; an object tunes the depth (against_track default =
        // the base speech track on the engine side).
        duck: duckOn ? { db: duckDb } : false,
        beat_markers: beatMarkers,
        rationale: `user: add music bed ${assetId} @ ${bedGain} dB${duckOn ? `, duck ${duckDb} dB under speech` : ', no duck'}`,
      })
      if (r.ok) {
        setResult(r.result as AddMusicResult)
      } else {
        setErr(humanFailureMessage(r.error, 'Music could not be added. Try again.'))
      }
    } catch {
      setErr('Cut did not answer. Try again.')
    } finally {
      setBusy(false)
    }
  }

  return (
    <Drawer
      title="Music bed"
      description="Place imported music under your video and lower it automatically while someone speaks."
      onClose={onClose}
      closeProps={{ 'data-cut-musicbed-close': '' }}
      scrimProps={{ 'data-cut-musicbed-scrim': '' }}
      data-cut-musicbed
      data-cut-musicbed-open="true"
    >
      <div className="dr-body">
        <AvailabilityGroup
          id="music-start" conditions={{ 'drawers.no-music': candidates.length === 0 }} blocked="replace"
          renderEmpty={(answer, line) => {
            const step = stepFor(answer)
            return (
              <div data-cut-musicbed-empty>
                <EmptyState
                  form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
                  action={step ? <Button variant="cut" data-cut-action="music-import" onClick={step.run}>{step.label}</Button> : undefined}
                />
              </div>
            )
          }}
        >
          <>
            <Select
              label="Music file" data-cut-musicbed-asset value={assetId}
              options={candidates.map((c) => ({ value: c.id, label: c.label }))}
              onChange={(id) => setAssetId(id)}
            />

            <div className="dr-field">
              <span className="dr-field__label">Music level <span className="dr-val" data-cut-musicbed-bedgain>{bedGain} dB</span></span>
              <Slider aria-label="Music level" data-cut-musicbed-bedgain-input min={-40} max={0} step={1} value={bedGain} onChange={setBedGain} defaultValue={BED_GAIN_DEFAULT} formatValue={(v) => `${v} dB`} />
            </div>

            <div className="dr-field">
              <Checkbox label="Lower music under speech" data-cut-musicbed-duck checked={duckOn} onChange={(e) => setDuckOn(e.target.checked)} />
              {duckOn && (
                <div className="dr-field">
                  <span className="dr-field__label">Reduce music by <span className="dr-val" data-cut-musicbed-duckdb>{Math.abs(duckDb)} dB</span></span>
                  <Slider aria-label="Reduce music by" data-cut-musicbed-duckdb-input min={-30} max={-1} step={1} value={duckDb} onChange={setDuckDb} defaultValue={DUCK_DB_DEFAULT} formatValue={(v) => `${Math.abs(v)} dB`} />
                </div>
              )}
            </div>

            <Checkbox label="Mark beats on the ruler" data-cut-musicbed-beats checked={beatMarkers} onChange={(e) => setBeatMarkers(e.target.checked)} />

            {/* The original footage audio lives on its own track; with no such track there is nothing to mute. */}
            {baseAudio && (
              <Checkbox label="Mute original video audio" data-cut-musicbed-mute-original checked={originalMuted} busy={muteBusy ? 'quiet' : undefined} onChange={() => void toggleOriginalMute()} />
            )}

            <p className="dr-note">Speech reductions and beat markers are saved with the project and shown directly on the timeline.</p>

            <Button variant="primary" data-cut-musicbed-apply busy={busy} onClick={() => void fire()}>{busy ? 'Placing…' : 'Add music bed'}</Button>

            {err && <Notice tone="error" live="assertive" data-cut-musicbed-error onDismiss={() => setErr(null)} dismissLabel="Dismiss" dismissProps={{ 'data-cut-musicbed-error-dismiss': '' }}>{err}</Notice>}

            {result && (
              <div className="dr-result" data-cut-musicbed-result role="status" aria-live="polite">
                <div className="dr-result__head">Music placed{result.created_track ? ' on a new track' : ''}</div>
                <dl className="dr-result__grid">
                  <dt>music level</dt>
                  <dd>{result.bed_gain_db} dB</dd>
                  <dt>duration</dt>
                  <dd>{(result.bed_duration_ms / 1000).toFixed(1)}s</dd>
                  <dt>speech reductions</dt>
                  <dd data-cut-musicbed-result-windows>{result.ducked_windows}</dd>
                  <dt>beat markers</dt>
                  <dd data-cut-musicbed-result-beats>{result.beats_marked}</dd>
                </dl>
                <div className="dr-note">The timeline now shows the music track, speech reductions, and beat markers.</div>
              </div>
            )}
          </>
        </AvailabilityGroup>
      </div>
    </Drawer>
  )
}
