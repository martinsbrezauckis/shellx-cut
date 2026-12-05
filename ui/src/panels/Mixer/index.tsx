// panels/Mixer — the audio MIXER drawer (per-track levels, mute, solo).
//
// Role: a track mixer over the existing per-track gain controls.
// Every AUDIO track gets a fader (edit.gain, dB), a Mute, and a Solo. Imported
// video sound is linked onto its own audio track; video tracks contribute pixels
// only, so exposing audio controls on them would store edits the mix never reads.
//
// MUTE and SOLO are NON-DESTRUCTIVE per-track FLAGS (Track.muted / Track.solo),
// toggled by the `edit.mute` / `edit.solo` verbs. The fader gain (edit.gain, dB) is
// INDEPENDENT — mute/solo never touch it, so a dialed-in level survives mute and a
// reload (this replaced an older mute that wrote -100 dB into the gain and lost the
// level on reload — mute/solo regression). The renderer resolves audibility at mix time
// (Project::audio_track_audible): a track plays iff !muted && (no track soloed ||
// this track soloed). Solo is now MULTI (any number of tracks can be soloed at
// once), derived from server truth — no local solo state. The displayed gain is the
// server's `gain_db`; a fader holds only a transient drag-draft committed on
// release (one edit.gain op per drag, not per tick).
//
// Every audio track gets a strip, empty or not (MixerStrip). With no project, or no
// audio track at all, the Mixer shows ONE sentence and its starting action.
//
// Caller: AppRightRail (the persistent Audio tab). Deps: lib/client (callVerb),
// ds/ (Button, EmptyState), ./MixerStrip + ./mixer.css.
import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb, exportUrl, type Project, type Track } from '../../lib/client'
import { editorMedia } from '../../lib/editorMedia'
import { publishUserActionFailure, publishUserActionMessage, runUserVerb } from '../../lib/userActionFeedback'
import { Button } from '../../ds/controls'
import { EmptyState } from '../../ds/feedback'
import { Select } from '../../ds/inputs'
import { OPEN_SURFACE_EVENT } from '../../ds/base'
import { AvailabilityGroup } from '../../lib/availability'
import { Icon } from '../../icons'
import { MixerStrip } from './MixerStrip'
import { mixerLoudnessKey, mixerMeasurementKey, mixerProjectScope, mixerSnapshotMatches } from './mixerIdentity'
import './mixer.css'

/** Don't decode a stem longer than this for the live meter (memory guard). */
const MAX_METER_MS = 12 * 60 * 1000


/** Integrated-loudness targets the Measure control offers (verify.loudness).
 *  Mirrors the engine's reference_targets: social -14, long-form/podcast -16,
 *  EBU R128 broadcast -23. -14 is the default (social), matching the verb. */
const LUFS_TARGETS: { value: number; label: string }[] = [
  { value: -14, label: '-14 social' },
  { value: -16, label: '-16 long-form' },
  { value: -23, label: '-23 broadcast' },
]

/** The source-only slice of the verify.loudness receipt shown in the Mixer. */
interface LoudnessReading {
  asset: string
  integrated_lufs: number
  target_lufs: number
}

export default function MixerDrawer({
  project,
  playheadMs,
  headOpId,
}: {
  project: Project | null
  /** Live playhead (ms) — the per-track meters sample each stem here. */
  playheadMs: number
  /** Latest applied op id — invalidates the decoded stems on every edit. */
  headOpId: string
}) {
  // The render graph mixes TrackKind::Audio only. Imported video sound is linked
  // to a sibling audio track, so video strips here would be non-functional. Every
  // audio track gets a strip, also an empty one (a track just added must appear).
  const tracks = (project?.tracks ?? []).filter((t) => t.kind === 'audio')
  const audioTrackIds = tracks.map((t) => t.id)
  // Only a track that holds a clip has a stem to meter.
  const meterTrackIds = tracks.filter((t) => t.clips.length > 0).map((t) => t.id)
  const [lufsTarget, setLufsTarget] = useState<number>(-14)
  const measurementKey = mixerMeasurementKey(project, headOpId, audioTrackIds)
  const loudnessKey = mixerLoudnessKey(measurementKey, lufsTarget)
  const currentMeasurementKey = useRef(measurementKey)
  currentMeasurementKey.current = measurementKey
  const currentLoudnessKey = useRef(loudnessKey)
  currentLoudnessKey.current = loudnessKey
  // SOLO is server truth now (Track.solo) — multiple tracks can be soloed. anySolo
  // drives the audibility derivation (a non-soloed track is silent while any solo
  // is active), mirroring the engine's Project::audio_track_audible.
  const anySolo = tracks.some((t) => t.solo)
  // track id → live fader value WHILE dragging (committed on release).
  const [draft, setDraft] = useState<Record<string, number>>({})
  const [trackToggleBusy, setTrackToggleBusy] = useState<Record<string, boolean>>({})
  const trackToggleBusyRef = useRef<Record<string, boolean>>({})
  // --- Source loudness (verify.loudness) -------------------------------------
  // The peak/RMS meters show the edited stem at the playhead. verify.loudness
  // measures one whole source asset; its receipt cannot prove edited-track LUFS.
  // One shared target selector drives every measurement (-14 social default).
  // Track id → source reading, scoped to the current project and revision.
  const [loudness, setLoudness] = useState<{ key: string; readings: Record<string, LoudnessReading> }>({ key: '', readings: {} })
  const [loudBusy, setLoudBusy] = useState<{ key: string; track: string } | null>(null)
  const currentLoudness = loudness.key === loudnessKey ? loudness.readings : {}

  /** The source asset id a track's loudness measures: the first MEDIA clip's
   *  asset (audio clips carry an `asset`; gaps do not). One asset
   *  per track is the honest unit — verify.loudness measures a source file, and a
   *  track is usually one stem / one source. Null = nothing to measure. */
  const trackAsset = useCallback((t: Track): string | null => {
    for (const c of t.clips) if ('asset' in c && c.asset) return c.asset
    return null
  }, [])

  /** Measure one track's first source asset against the selected target. */
  const measureLoudness = useCallback(
    async (t: Track) => {
      const asset = trackAsset(t)
      if (!asset || loudBusy?.key === loudnessKey) return
      const requestKey = loudnessKey
      setLoudBusy({ key: requestKey, track: t.id })
      try {
        const r = await callVerb('verify.loudness', {
          asset,
          target_lufs: lufsTarget,
        })
        if (currentLoudnessKey.current !== requestKey) return
        if (!r.ok) {
          publishUserActionFailure('verify.loudness', r, `Could not measure source loudness for track ${t.id}.`)
          return
        }
        const res = r.result as Partial<LoudnessReading> | undefined
        if (res == null || typeof res.integrated_lufs !== 'number') return
        setLoudness((m) => ({
          key: requestKey,
          readings: { ...(m.key === requestKey ? m.readings : {}), [t.id]: {
            asset,
            integrated_lufs: res.integrated_lufs as number,
            target_lufs: res.target_lufs ?? lufsTarget,
          } },
        }))
      } catch {
        if (currentLoudnessKey.current === requestKey) {
          publishUserActionMessage(`Could not measure source loudness for track ${t.id}: the local engine is unreachable.`)
        }
      } finally {
        setLoudBusy((busy) => busy?.key === requestKey ? null : busy)
      }
    },
    [trackAsset, lufsTarget, loudBusy, loudnessKey],
  )

  // --- per-track meters (v2b) ------------------------------------------------
  // Each AUDIO track's STEM (export.audio{track}) is the track's exact mix
  // contribution (stems sum to the full mix bit-for-bit). Decode each stem ONCE per
  // edit, then sample it at the dead-reckoned playhead — no extra audio playback, so
  // it adds no sound and is fully headless-verifiable. (Video tracks don't feed the
  // engine audio mix, so they get no live meter.)
  const ctxRef = useRef<AudioContext | null>(null)
  const meterMountedRef = useRef(true)
  useEffect(() => {
    meterMountedRef.current = true
    return () => {
      meterMountedRef.current = false
      const ctx = ctxRef.current
      ctxRef.current = null
      if (ctx && ctx.state !== 'closed') void ctx.close().catch(() => {})
    }
  }, [])
  const [stems, setStems] = useState<Map<string, { channels: Float32Array[]; sampleRate: number }>>(
    new Map(),
  )
  const stemsForOp = useRef<string>('__unset__')
  const projectKey = mixerProjectScope(project)

  // Dead-reckoned timeline clock: the playhead prop updates ~10 Hz; between updates
  // we extrapolate while it is advancing so the meters move smoothly at 60 fps.
  const phRef = useRef({ ms: 0, at: 0, playing: false })
  const timeRef = useRef(0)
  useEffect(() => {
    const now = performance.now()
    const prev = phRef.current
    const advancing = playheadMs > prev.ms && now - prev.at < 400
    phRef.current = { ms: playheadMs, at: now, playing: advancing }
    if (!advancing) timeRef.current = playheadMs
  }, [playheadMs])
  useEffect(() => {
    let raf = 0
    const tick = () => {
      const { ms, at, playing } = phRef.current
      timeRef.current = playing ? ms + (performance.now() - at) : ms
      raf = requestAnimationFrame(tick)
    }
    raf = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(raf)
  }, [])
  const getTimeMs = useCallback(() => timeRef.current, [])

  // Fetch + decode each audio track's stem when the edit (headOpId) or the track
  // set changes. Long timelines are skipped (memory guard) → that track shows no meter.
  const trackKey = meterTrackIds.join(',')
  useEffect(() => {
    const op = headOpId || '0'
    if (stemsForOp.current === measurementKey) return
    let cancelled = false
    const abort = new AbortController()
    const ids = trackKey ? trackKey.split(',') : []
    const run = async () => {
      if (!meterMountedRef.current || cancelled) return
      if (!ids.length) {
        setStems(new Map())
        stemsForOp.current = measurementKey
        return
      }
      if (!ctxRef.current) {
        const Ctx =
          window.AudioContext ||
          (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext
        if (!Ctx) return
        ctxRef.current = new Ctx()
      }
      const ctx = ctxRef.current
      const next = new Map<string, { channels: Float32Array[]; sampleRate: number }>()
      for (const id of ids) {
        if (cancelled || !meterMountedRef.current || currentMeasurementKey.current !== measurementKey) return
        try {
          const r = await callVerb('export.audio', {
            format: 'wav',
            track: id,
            scratch: `stem_${id.toLowerCase().replace(/[^a-z0-9_]/g, '_').slice(0, 27)}`,
            rationale: 'mixer per-track meter stem',
          })
          if (cancelled || currentMeasurementKey.current !== measurementKey) return
          if (!r.ok) continue
          const res = r.result as { path?: string; duration_ms?: number }
          if (!res?.path || (res.duration_ms ?? 0) > MAX_METER_MS) continue
          const currentProject = await callVerb('project.state', {})
          const currentSnapshot = currentProject.ok ? (currentProject.result as Project | null) ?? null : null
          if (cancelled || currentMeasurementKey.current !== measurementKey || !currentProject.ok ||
              !mixerSnapshotMatches(project, currentSnapshot)) return
          const url = exportUrl(res.path)
          const resource = `${url}${url.includes('?') ? '&' : '?'}v=${encodeURIComponent(op)}`
          const ticket = await editorMedia.mint(resource)
          const response = await fetch(ticket.url, { signal: abort.signal, redirect: 'error' })
          if (!response.ok) continue
          const ab = await response.arrayBuffer()
          if (cancelled || currentMeasurementKey.current !== measurementKey) return
          const audio = await ctx.decodeAudioData(ab)
          if (cancelled || !meterMountedRef.current || currentMeasurementKey.current !== measurementKey) return
          const channels: Float32Array[] = []
          for (let c = 0; c < audio.numberOfChannels; c++) channels.push(audio.getChannelData(c))
          if (!cancelled && currentMeasurementKey.current === measurementKey) next.set(id, { channels, sampleRate: audio.sampleRate })
        } catch {
          /* stem unavailable / decode failed → this track simply gets no meter */
        }
      }
      if (!cancelled && currentMeasurementKey.current === measurementKey) {
        setStems(next)
        stemsForOp.current = measurementKey
      }
    }
    void run()
    return () => {
      cancelled = true
      abort.abort()
    }
  }, [measurementKey, trackKey])

  const setGain = useCallback((trackId: string, db: number, why: string) => {
    void runUserVerb('edit.gain', { track: trackId, db, rationale: why }, `Could not change the level of track ${trackId}.`)
  }, [])

  // Pan/balance (edit.pan) — commit-on-release like the fader; the slider
  // holds only a transient drag-draft. Double-click snaps back to center.
  const setPan = useCallback((trackId: string, pan: number) => {
    const label = pan === 0 ? 'center' : pan > 0 ? `R${Math.round(pan * 100)}` : `L${Math.round(-pan * 100)}`
    void runUserVerb('edit.pan', { track: trackId, pan, rationale: `set ${trackId} pan ${label}` }, `Could not change the pan of track ${trackId}.`)
  }, [])
  const [panDraft, setPanDraft] = useState<Record<string, number>>({})

  // Server truth — NON-DESTRUCTIVE flags (Track.muted / Track.solo). Mute/solo no
  // longer touch the gain, so the fader level is independent and survives a reload.
  const isMuted = (t: Track) => !!t.muted

  // Audible IN THE MIX (mirror of the engine rule): plays iff not muted AND
  // (nothing soloed OR this track soloed). Drives the meter's active state so a
  // soloed-out / muted strip reads as silenced.
  const isAudible = (t: Track) => !t.muted && (!anySolo || !!t.solo)

  const setTrackToggle = useCallback((key: string, on: boolean) => {
    const next = { ...trackToggleBusyRef.current }
    if (on) next[key] = true
    else delete next[key]
    trackToggleBusyRef.current = next
    setTrackToggleBusy(next)
  }, [])

  const toggleTrackFlag = useCallback(async (verb: 'mute' | 'solo', t: Track) => {
    const key = `${verb}:${t.id}`
    if (trackToggleBusyRef.current[key]) return
    setTrackToggle(key, true)
    try {
      if (verb === 'mute') {
        await runUserVerb('edit.mute', {
          track: t.id,
          on: !t.muted,
          rationale: `${t.muted ? 'unmute' : 'mute'} ${t.id}`,
        }, `Could not ${t.muted ? 'unmute' : 'mute'} track ${t.id}.`)
      } else {
        await runUserVerb('edit.solo', {
          track: t.id,
          on: !t.solo,
          rationale: `${t.solo ? 'un-solo' : 'solo'} ${t.id}`,
        }, `Could not ${t.solo ? 'clear solo on' : 'solo'} track ${t.id}.`)
      }
    } finally {
      setTrackToggle(key, false)
    }
  }, [setTrackToggle])

  // Toggle the mute FLAG (edit.mute). One op; gain untouched.
  const toggleMute = (t: Track) => {
    void toggleTrackFlag('mute', t)
  }

  // Toggle the solo FLAG (edit.solo) — independent per track (multi-solo).
  const toggleSolo = (t: Track) => {
    void toggleTrackFlag('solo', t)
  }

  const clearDraft = (set: typeof setDraft, id: string) => set((d) => {
    const next = { ...d }
    delete next[id]
    return next
  })

  // The Mixer's own place when its thing is missing: one sentence + the starting action (AvailabilityGroup renderEmpty).
  const openProjects = () => document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'projects' } }))
  const addAudioTrack = () => void runUserVerb(
    'edit.add_track',
    { kind: 'audio', rationale: 'user: add audio track (mixer)' },
    'Could not add an audio track.',
  )

  const body = (
    <AvailabilityGroup
      id="mixer-start"
      conditions={{ 'project.none': !project, 'preview.no-audio-tracks': !!project && tracks.length === 0 }}
      blocked="replace"
      renderEmpty={(answer, line) => (
        <EmptyState
          form="rail"
          variant="no-content"
          answer={answer}
          group={line.group}
          id={line.id}
          data-cut-mixer-empty
          action={project
            ? <Button variant="cut" size="sm" icon={<Icon name="plus" size={14} />} data-cut-mixer-add-audio onClick={addAudioTrack}>Add audio track</Button>
            : <Button variant="secondary" size="sm" data-cut-action="mixer-open-projects" onClick={openProjects}>Open Projects</Button>}
        />
      )}
    >
    <div className="mx-body">
      {/* Loudness target — the integrated-LUFS standard the "Measure" buttons check
          each track against (verify.loudness). -14 social is the engine default;
          -16 long-form/podcast; -23 EBU R128 broadcast. */}
      <div className="mx-loud-target" data-cut-mixer-loud-target>
        <span className="mx-loud-target-label">Loudness target</span>
        <Select
          size="sm"
          className="mx-loud-select"
          data-cut-mixer-loud-target-select
          aria-label="Loudness target"
          value={lufsTarget}
          options={LUFS_TARGETS}
          onChange={(value) => setLufsTarget(value)}
        />
      </div>
      {/* Add-audio-track (edit.add_track{kind:'audio'}): video-track add lives in the
          Layer panel and the drop-below-lanes. */}
      <Button size="sm" icon={<Icon name="plus" size={14} />} data-cut-mixer-add-audio tooltip="Add a new audio track" onClick={addAudioTrack}>
        Add audio track
      </Button>
      {tracks.map((t) => {
        const asset = trackAsset(t)
        const stemsReady = stemsForOp.current === measurementKey
        const stem = stemsReady ? stems.get(t.id) : undefined
        const busyHere = loudBusy?.key === loudnessKey
        return (
          <MixerStrip
            key={t.id}
            track={t}
            // The fader ALWAYS shows the server gain (mute/solo no longer touch it).
            db={draft[t.id] ?? (t.gain_db ?? 0)}
            pan={panDraft[t.id] ?? (t.pan ?? 0)}
            muted={isMuted(t)}
            soloed={!!t.solo}
            muteBusy={!!trackToggleBusy[`mute:${t.id}`]}
            soloBusy={!!trackToggleBusy[`solo:${t.id}`]}
            audible={isAudible(t)}
            channels={stem?.channels ?? null}
            sampleRate={stem?.sampleRate ?? 48000}
            getTimeMs={getTimeMs}
            revisionKey={`${projectKey}:${headOpId}`}
            loudness={{
              asset,
              sourceName: asset ? (project?.assets[asset]?.path.split(/[\\/]/).pop() || asset) : null,
              reading: currentLoudness[t.id] ?? null,
              measuring: busyHere && loudBusy?.track === t.id,
              otherMeasuring: busyHere && loudBusy?.track !== t.id,
            }}
            onGainDraft={(v) => setDraft((d) => ({ ...d, [t.id]: v }))}
            onGainCommit={(v) => {
              setGain(t.id, v, `set ${t.id} level ${v.toFixed(1)} dB`)
              clearDraft(setDraft, t.id)
            }}
            onPanDraft={(v) => setPanDraft((d) => ({ ...d, [t.id]: v }))}
            onPanCommit={(v) => {
              if (v !== (t.pan ?? 0)) setPan(t.id, v)
              clearDraft(setPanDraft, t.id)
            }}
            onToggleMute={() => toggleMute(t)}
            onToggleSolo={() => toggleSolo(t)}
            onMeasure={() => void measureLoudness(t)}
          />
        )
      })}
    </div>
    </AvailabilityGroup>
  )

  return (
    <section className="mx-drawer" data-cut-mixer data-cut-mixer-open="true" data-cut-mixer-embed aria-label="Audio mixer">
      {body}
    </section>
  )
}
