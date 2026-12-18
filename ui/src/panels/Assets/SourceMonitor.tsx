import { useEffect, useMemo, useRef, useState } from 'react'
import { Availability, availabilitySentence, greyAnswer, useAvailability, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Select, TextField } from '../../ds/inputs'
import { MediaPlayer } from '../../ds/containers'
import { Dialog } from '../../ds/overlays'
import { callVerb, sourceUrl, type Project } from '../../lib/client'
import { formatTemporalTime as formatTime } from '../../lib/formatTemporalTime'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { humanFailureMessage } from '../../lib/userActionFeedback'
import { scopeMediaUrl } from '../../lib/mediaScope'
import { useEditorMediaElement } from '../../lib/useEditorMediaElement'
import { useEditorMediaUrl } from '../../lib/useEditorMediaUrl'
import {
  overwriteSourceRange,
  overwriteSourceStill,
  placeLinkedAV,
  resolvePlacementTargets,
  sourceOverwriteTrackTargets,
  STILL_OVERWRITE_DEFAULT_DURATION_MS,
  STILL_OVERWRITE_MAX_DURATION_MS,
  STILL_OVERWRITE_MIN_DURATION_MS,
} from '../../lib/placement'
import { laidToLinkedPlacementPosition, laidToSharedEditorialPosition } from '../Timeline/layout'
import { revealRegisteredSource } from '../../lib/tauri'
import { requestSourceNavigation } from '../../app/sourceNavigation'
import { Icon } from '../../icons'
import { useReleasedMediaRef } from '../Preview/mediaElementRelease'
import { assetUsesFromSequenceIndex, type AssetUse } from './assetUses'
import { DrawnTitlePreview } from './DrawnTitlePreview'
import { assetMediaKind } from './mediaReadiness'
import SourceWaveform from './SourceWaveform'
import './source-monitor.css'

export interface SourceMonitorAsset {
  id: string
  name: string
  kind: 'video' | 'audio' | 'image'
  durationMs: number
  hasAudio?: boolean
  proxy?: string
}

interface SourceMonitorProps {
  asset: SourceMonitorAsset
  project: Project
  playheadMs: number
  initialMs?: number
  onProjectChanged?: () => void | Promise<void>
  onSequenceChanged?: () => void | Promise<void>
  onClose: () => void
}

const revealUses = (list: HTMLElement | null) => list?.scrollIntoView({ block: 'nearest' })

export default function SourceMonitor({ asset, project, playheadMs, initialMs = 0, onProjectChanged, onSequenceChanged, onClose }: SourceMonitorProps) {
  const desktopAvailability = useAvailability('shell.desktop')
  const mediaRef = useRef<HTMLMediaElement | null>(null)
  const releasedMediaRef = useReleasedMediaRef(mediaRef)
  const overwriteButtonRef = useRef<HTMLButtonElement | null>(null)
  const overwriteFocusPending = useRef(false)
  const backdropArmedAt = useRef(Date.now() + 500)
  const initialSeekApplied = useRef(false)
  // The engine edits the registered source. A proxy can be shorter or include audio padding.
  const registeredMs = Number.isFinite(asset.durationMs) ? Math.max(0, Math.round(asset.durationMs)) : 0
  const [measuredMs, setMeasuredMs] = useState(0)
  const durationMs = registeredMs || measuredMs
  const playableMs = Math.min(durationMs, measuredMs || durationMs)
  const [stillDurationInput, setStillDurationInput] = useState(String(STILL_OVERWRITE_DEFAULT_DURATION_MS / 1000))
  const [positionMs, setPositionMs] = useState(Math.max(0, Math.round(initialMs)))
  const currentMs = Math.min(positionMs, playableMs)
  const [markedIn, setMarkedIn] = useState(0)
  const [markedOut, setMarkedOut] = useState<number | null>(null)
  const sourceOut = Math.min(markedOut ?? durationMs, durationMs)
  const sourceIn = Math.min(markedIn, Math.max(0, sourceOut - 1))
  const [operation, setOperation] = useState<'insert' | 'overwrite' | null>(null)
  const [playing, setPlaying] = useState(false)
  const [note, setNote] = useState<string | null>(null)
  const [sourceFileBusy, setSourceFileBusy] = useState(false)
  const source = project.assets?.[asset.id]
  const isTitle = !!source && assetMediaKind(source) === 'title'
  const isStill = asset.kind === 'image'
  const mediaResource = (asset.proxy ? scopeMediaUrl(asset.proxy) : '') || sourceUrl(asset.id)
  const mediaSrc = useEditorMediaElement(mediaRef, isStill || isTitle ? null : mediaResource, message => {
    setPlaying(false)
    setNote(message)
  })
  const stillSrc = useEditorMediaUrl(isStill ? sourceUrl(asset.id) : null, message => setNote(message))
  const overwriteTargets = useMemo(() => sourceOverwriteTrackTargets(project), [project])
  const sourceHasVideo = asset.kind === 'video' || isStill
  // Placement keeps its existing boolean readiness; availability keeps the raw probe.
  const sourceHasAudio = !isStill && (asset.kind === 'audio' || !!asset.hasAudio)
  const streamSubject = { streams: { video: sourceHasVideo, audio: isStill ? false : asset.kind === 'audio' ? true : asset.hasAudio } }
  const videoTargets = sourceHasVideo ? overwriteTargets.video : []
  const audioTargets = sourceHasAudio ? overwriteTargets.audio : []
  // Every track of the kind is listed; a locked one stays in the list, dimmed, with its reason.
  const allVideoTracks = sourceHasVideo ? project.tracks.filter((track) => track.kind === 'video') : []
  const allAudioTracks = sourceHasAudio ? project.tracks.filter((track) => track.kind === 'audio') : []
  const trackOptions = (tracks: readonly { id: string; locked?: boolean }[]) => [
    { value: '', label: 'Off' },
    ...tracks.map((track) => track.locked
      ? { value: track.id, label: `${track.id} · locked`, availability: greyAnswer({ 'track.locked-target': true }) }
      : { value: track.id, label: track.id }),
  ]
  const videoAnswer = useControl('source-target-video', {
    'library.assets-no-video-track': sourceHasVideo && allVideoTracks.length === 0,
    'track.locked-target': sourceHasVideo && allVideoTracks.length > 0 && videoTargets.length === 0,
  })
  const audioAnswer = useControl('source-target-audio', {
    'library.assets-no-audio-track': sourceHasAudio && allAudioTracks.length === 0,
    'track.locked-target': sourceHasAudio && allAudioTracks.length > 0 && audioTargets.length === 0,
  })
  const [videoTarget, setVideoTarget] = useState<string | null>(() => videoTargets[0] ?? null)
  const [audioTarget, setAudioTarget] = useState<string | null>(() => audioTargets[0] ?? null)
  const [videoTargetTouched, setVideoTargetTouched] = useState(false)
  const [audioTargetTouched, setAudioTargetTouched] = useState(false)
  const busy = operation !== null
  const stillDurationMs = Math.round(Number(stillDurationInput) * 1000)
  const stillDurationValid = Number.isFinite(stillDurationMs)
    && stillDurationMs >= STILL_OVERWRITE_MIN_DURATION_MS
    && stillDurationMs <= STILL_OVERWRITE_MAX_DURATION_MS

  useEffect(() => {
    setVideoTarget((current) => {
      if (current && videoTargets.includes(current)) return current
      return videoTargetTouched ? null : videoTargets[0] ?? null
    })
  }, [videoTargetTouched, videoTargets])

  useEffect(() => {
    setAudioTarget((current) => {
      if (current && audioTargets.includes(current)) return current
      return audioTargetTouched ? null : audioTargets[0] ?? null
    })
  }, [audioTargetTouched, audioTargets])
  const [usesOpen, setUsesOpen] = useState(false)
  const [uses, setUses] = useState<AssetUse[] | null>(null)
  const [usesTruncated, setUsesTruncated] = useState(false)
  const [usesBusy, setUsesBusy] = useState(false)
  const [useBusy, setUseBusy] = useState<string | null>(null)
  const [usesNote, setUsesNote] = useState<string | null>(null)

  const syncDuration = () => {
    const seconds = mediaRef.current?.duration
    if (!seconds || !Number.isFinite(seconds)) return
    const measured = Math.max(0, Math.round(seconds * 1000))
    setMeasuredMs(measured)
    if (!initialSeekApplied.current && mediaRef.current) {
      const endMs = Math.min(registeredMs || measured, measured)
      const seekMs = Math.max(0, Math.min(endMs - 1, Math.round(initialMs)))
      mediaRef.current.currentTime = seekMs / 1000
      setPositionMs(seekMs)
      initialSeekApplied.current = true
    }
  }

  const markIn = () => {
    if (busy || !durationMs) return
    setMarkedIn(Math.min(currentMs, sourceOut - 1, playableMs - 1))
    setNote(null)
  }

  const markOut = () => {
    if (busy || !durationMs) return
    setMarkedOut(Math.max(currentMs, sourceIn + 1))
    setNote(null)
  }

  const togglePlayback = async () => {
    const media = mediaRef.current
    if (!media) return
    setNote(null)
    if (!media.paused) {
      media.pause()
      return
    }
    try {
      await media.play()
    } catch {
      setPlaying(false)
      setNote('This source could not be played.')
    }
  }

  const seekSource = (nextMs: number) => {
    const media = mediaRef.current
    if (!media || durationMs <= 0) return
    const next = Math.max(0, Math.min(playableMs, Math.round(nextMs)))
    media.currentTime = next / 1000
    // Show the waveform seek immediately, before the native seek event arrives.
    setPositionMs(next)
    setNote(null)
  }

  const markedRangeReady = sourceOut > sourceIn
  const insertTargets = useMemo(
    () => resolvePlacementTargets(project, { asset: asset.id, kind: asset.kind }),
    [asset.id, asset.kind, project],
  )
  const insertPosition = useMemo(
    () => laidToLinkedPlacementPosition(
      project,
      playheadMs,
      [insertTargets.videoTrack, sourceHasAudio ? insertTargets.audioTrack : undefined],
      asset.kind === 'video' && !!asset.hasAudio && (!insertTargets.videoTrack || !insertTargets.audioTrack),
    ),
    [asset.hasAudio, asset.kind, insertTargets.audioTrack, insertTargets.videoTrack, playheadMs, project, sourceHasAudio],
  )
  // Insert and Overwrite: the first condition that holds is the one reason shown (rules in grey/library.ts).
  // Own running work is shown as busy by the button; a second click while it runs is ignored.
  const sourceLoading = durationMs <= 0
  const insertAnswer = useControl('source-insert', {
    'library.assets-source-loading': !isStill && sourceLoading,
    'library.assets-crossfade-at-playhead': !isStill && !insertPosition.ok,
  })
  const insertState = busy
    ? 'busy'
    : !markedRangeReady
      ? 'range-invalid'
      : !insertPosition.ok
        ? 'position-conflict'
        : 'ready'

  const insert = async () => {
    if (busy || !markedRangeReady || !insertPosition.ok) return
    setOperation('insert')
    setNote(null)
    try {
      const result = await placeLinkedAV({
        asset: asset.id,
        kind: asset.kind,
        at_ms: insertPosition.atMs,
        src_range_ms: [sourceIn, sourceOut],
        ripple: true,
        rationale: `insert source range ${sourceIn}-${sourceOut}ms from ${asset.id}`,
        videoTrack: insertTargets.videoTrack,
        audioTrack: insertTargets.audioTrack,
        project,
      })
      if (!result.ok) {
        setNote(result.error && result.error.code !== 'io'
          ? humanFailureMessage(result.error, 'The range could not be inserted')
          : 'The range could not be inserted. Try again.')
      } else {
        setNote(`Inserted ${formatTime(sourceOut - sourceIn)} at ${formatTime(playheadMs)}`)
      }
    } catch {
      setNote('The range could not be inserted. Try again.')
    } finally {
      setOperation(null)
    }
  }

  const overwriteAudioTarget = isStill ? null : audioTarget
  const hasOverwriteTarget = !!videoTarget || !!overwriteAudioTarget
  const overwritePosition = useMemo(
    () => laidToSharedEditorialPosition(project, playheadMs, [videoTarget, overwriteAudioTarget]),
    [overwriteAudioTarget, playheadMs, project, videoTarget],
  )
  const overwriteAnswer = useControl('source-overwrite', {
    'library.assets-source-loading': !isStill && sourceLoading,
    'library.assets-still-length': isStill && !stillDurationValid,
    'library.assets-no-target': !hasOverwriteTarget,
    'library.assets-crossfade-at-playhead': !overwritePosition.ok,
  })
  const overwriteState = busy
    ? 'busy'
    : isStill && !stillDurationValid
      ? 'duration-invalid'
      : !isStill && !markedRangeReady
        ? 'range-invalid'
        : !hasOverwriteTarget
          ? 'empty-target'
          : !overwritePosition.ok
            ? 'position-conflict'
            : 'ready'

  useEffect(() => {
    if (operation !== null || !overwriteFocusPending.current) return
    // Effects run after React has committed the enabled button. Focusing from
    // the async handler's finally block can race that commit and silently
    // leave focus on document.body in native WebView2/WKWebView.
    overwriteFocusPending.current = false
    overwriteButtonRef.current?.focus({ preventScroll: true })
  }, [operation])

  const overwrite = async () => {
    if (busy || !hasOverwriteTarget || !overwritePosition.ok || (!isStill && !markedRangeReady) || (isStill && !stillDurationValid)) return
    setOperation('overwrite')
    setNote(null)
    try {
      const result = isStill
        ? await overwriteSourceStill({
          asset: asset.id,
          atMs: overwritePosition.atMs,
          videoTrack: videoTarget,
          durationMs: stillDurationMs,
          rationale: `overwrite still for ${stillDurationMs}ms from ${asset.id}`,
        })
        : await overwriteSourceRange({
          asset: asset.id,
          atMs: overwritePosition.atMs,
          sourceRangeMs: [sourceIn, sourceOut],
          videoTrack: videoTarget,
          audioTrack: overwriteAudioTarget,
          rationale: `overwrite source range ${sourceIn}-${sourceOut}ms from ${asset.id}`,
        })
      if (!result.ok) {
        setNote(messageWithNextStep(result.error, 'The range could not be overwritten.'))
      } else {
        const destinations = [videoTarget && `V ${videoTarget}`, !isStill && audioTarget && `A ${audioTarget}`].filter(Boolean).join(' + ')
        setNote(isStill
          ? `Overwrote ${destinations} for ${(stillDurationMs / 1000).toFixed(1)}s at ${formatTime(playheadMs)}`
          : `Overwrote ${destinations} at ${formatTime(playheadMs)}`)
      }
    } catch {
      setNote('The range could not be overwritten. Try again.')
    } finally {
      overwriteFocusPending.current = true
      setOperation(null)
    }
  }

  const toggleUses = async () => {
    if (usesBusy) return
    if (usesOpen) return setUsesOpen(false)
    setUsesOpen(true)
    setUsesBusy(true)
    setUsesNote(null)
    try {
      // Filter by the stable asset id on the server before applying the bounded
      // result limit. Text search can match sequence/track/id/label collisions
      // that would otherwise crowd this asset's real occurrences out of 500.
      const result = await callVerb('project.sequence_index', { asset: asset.id, kind: 'clip', limit: 500 })
      if (!result.ok || !result.result) {
        setUses(null)
        setUsesTruncated(false)
        setUsesNote('The uses could not be loaded. Try again.')
        return
      }
      const next = assetUsesFromSequenceIndex(result.result, asset.id)
      setUses(next.uses)
      setUsesTruncated(next.truncated)
    } catch {
      setUses(null)
      setUsesTruncated(false)
      setUsesNote('Cut could not be reached. Try again.')
    } finally {
      setUsesBusy(false)
    }
  }

  const revealInSurface = (destination: 'project' | 'library') => {
    onClose()
    // Finish the dialog-close transaction before moving the app layout so the
    // target card is visible rather than mounted behind this blocking overlay.
    requestAnimationFrame(() => requestSourceNavigation(destination, asset.id))
  }

  const revealSourceFile = async () => {
    if (desktopAvailability.state === 'absent') return setNote(availabilitySentence('shell.desktop'))
    if (sourceFileBusy) return
    setSourceFileBusy(true)
    const reply = await revealRegisteredSource(asset.id)
    setSourceFileBusy(false)
    setNote(reply.message)
  }

  const openUse = async (use: AssetUse) => {
    if (useBusy) return
    if (use.offline) {
      setUsesNote('Relink this source first.')
      return
    }
    setUseBusy(use.clipId)
    setUsesNote(null)
    try {
      if (use.sequenceId !== (project.active_sequence ?? 'seq1')) {
        const switched = await callVerb('project.sequence_switch', {
          id: use.sequenceId,
          rationale: 'human: open Source Monitor asset use',
        })
        if (!switched.ok) {
          setUsesNote('That sequence could not be opened.')
          return
        }
        await (onSequenceChanged ?? onProjectChanged)?.()
      }
      const jumped = await callVerb('ui.playhead', { at_ms: use.atMs })
      if (!jumped.ok) {
        // The UI command bridge intentionally reports an already-satisfied
        // playhead as a conflict. Verify that state instead of leaving a
        // successfully switched occurrence trapped behind this modal.
        const ui = await callVerb('ui.state', {})
        if (!ui.ok || ui.result?.playhead_ms !== use.atMs) {
          setUsesNote('The playhead could not be moved.')
          return
        }
      }
      onClose()
    } catch {
      setUsesNote('Cut could not be reached. Try again.')
    } finally {
      setUseBusy(null)
    }
  }

  const mediaProps = {
    ref: releasedMediaRef,
    className: 'source-monitor__media',
    src: mediaSrc,
    preload: 'metadata' as const,
    onLoadedMetadata: syncDuration,
    onDurationChange: syncDuration,
    onTimeUpdate: () => setPositionMs(Math.max(0, Math.round((mediaRef.current?.currentTime ?? 0) * 1000))),
    onSeeked: () => setPositionMs(Math.max(0, Math.round((mediaRef.current?.currentTime ?? 0) * 1000))),
    onPlay: () => setPlaying(true),
    onPause: () => setPlaying(false),
    onEnded: () => setPlaying(false),
    onError: () => setPlaying(false),
  }

  const overwriteReason = overwriteAnswer.state !== 'ready' ? overwriteAnswer.reason : null

  return (
    <Dialog
      size="lg"
      className="source-monitor"
      title={<span className="source-monitor__title" data-cut-source-monitor-title>{asset.name}</span>}
      description="Source monitor"
      closeLabel="Close source monitor"
      closeProps={{ 'data-cut-source-monitor-close': '' }}
      scrimProps={{ 'data-cut-source-monitor-backdrop': '' }}
      data-cut-source-monitor={asset.id}
      data-cut-source-monitor-kind={isTitle ? 'title' : asset.kind}
      // A process-bound native menu click can finish after this dialog mounts on Linux/Wayland: a click on the
      // scrim in the first half second is ignored so one click cannot both open and dismiss the monitor.
      onClose={(reason) => {
        if (reason === 'scrim' && Date.now() < backdropArmedAt.current) return
        onClose()
      }}
      meta={<span className="source-monitor__target">Playhead {formatTime(playheadMs)}</span>}
      footer={(
        <div className="source-monitor__footer">
          {(note ?? usesNote) && <span className="source-monitor__note" data-cut-source-note>{note ?? usesNote}</span>}
          <Button size="sm" data-cut-action="source-monitor-all-uses" data-cut-source-all-uses
            aria-expanded={usesOpen} busy={usesBusy}
            onClick={() => void toggleUses()}
          >
            {usesBusy ? 'Loading' : usesOpen ? 'Hide uses' : 'All uses'}
          </Button>
          <div className="source-monitor__reveal-actions" role="group" aria-label="Reveal registered source">
            <Button size="sm" data-cut-action="reveal-source-project" data-cut-source-reveal-project={asset.id} tooltip="Reveal this exact registered asset in Project Assets" icon={<Icon name="projectOpen" size={14} />} onClick={() => revealInSurface('project')}>Project</Button>
            <Button size="sm" data-cut-action="reveal-source-library" data-cut-source-reveal-library={asset.id} tooltip="Reveal this exact registered asset in the cross-project Library" icon={<Icon name="folder" size={14} />} onClick={() => revealInSurface('library')}>Library</Button>
            <Availability rule="shell.desktop">
              <Button size="sm" data-cut-action="reveal-source-file" data-cut-source-reveal-file={asset.id} busy={sourceFileBusy} tooltip="Reveal this registered local source file in the desktop file manager" icon={<Icon name="file" size={14} />} onClick={() => void revealSourceFile()}>{sourceFileBusy ? 'Revealing' : 'Source file'}</Button>
            </Availability>
          </div>
          {!isTitle && <div className="source-monitor__actions">
            {!isStill && (
              <Button
                data-cut-action="source-insert" data-cut-source-insert
                data-cut-source-insert-state={insertState}
                availability={insertAnswer}
                busy={operation === 'insert'}
                tooltip="Insert the marked source range at the playhead"
                icon={<Icon name="plus" size={14} />}
                onClick={() => void insert()}
              >
                {operation === 'insert' ? 'Inserting' : 'Insert range'}
              </Button>
            )}
            <Button
              ref={overwriteButtonRef}
              variant="primary"
              data-cut-action="source-overwrite" data-cut-source-overwrite
              data-cut-source-overwrite-state={overwriteState}
              availability={overwriteAnswer}
              busy={operation === 'overwrite'}
              tooltip="Replace the selected destinations at the playhead"
              onClick={() => void overwrite()}
            >
              {operation === 'overwrite' ? 'Overwriting' : isStill ? 'Overwrite still' : 'Overwrite range'}
            </Button>
          </div>}
        </div>
      )}
    >
      {isTitle ? <DrawnTitlePreview project={project} assetId={asset.id} /> : <>
      {isStill
        ? <div className="source-monitor__stage source-monitor__stage--image">
            <img className="source-monitor__still" data-cut-source-still-preview src={stillSrc} alt={`Still preview: ${asset.name}`} onError={() => setNote('This still could not be shown.')} />
          </div>
        : <MediaPlayer className={`source-monitor__stage source-monitor__stage--${asset.kind}`} label={`Source: ${asset.name}`}
            failure="This source could not play. Check the file and reopen Source Monitor.">
            {asset.kind === 'video' ? <video {...mediaProps} playsInline /> : <audio {...mediaProps} />}
          </MediaPlayer>}
      {!isStill && <div className="source-monitor__readout" aria-live="polite">
        <span data-cut-source-current>{formatTime(currentMs)}</span>
        <Button
          size="sm"
          className="source-monitor__transport"
          data-cut-action="source-monitor-play"
          data-cut-source-play
          aria-label={playing ? 'Pause source' : 'Play source'}
          pressed={playing}
          icon={<Icon name={playing ? 'pause' : 'play'} size={14} />}
          onClick={() => void togglePlayback()}
        >
          {playing ? 'Pause' : 'Play'}
        </Button>
        <span>{formatTime(durationMs)}</span>
      </div>}

      {!isStill && sourceHasAudio && <SourceWaveform
        asset={asset.id}
        durationMs={durationMs}
        currentMs={currentMs}
        inMs={sourceIn}
        outMs={sourceOut}
        onSeek={seekSource}
      />}

      {!isStill && <div className="source-monitor__marks">
        <Button size="sm" data-cut-source-mark-in onClick={markIn}>Mark In</Button>
        <output data-cut-source-in>{formatTime(sourceIn)}</output>
        <span className="source-monitor__range">{formatTime(sourceOut - sourceIn)}</span>
        <output data-cut-source-out>{formatTime(sourceOut)}</output>
        <Button size="sm" data-cut-source-mark-out onClick={markOut}>Mark Out</Button>
      </div>}

      <div className="source-monitor__targets" data-cut-source-targets data-cut-source-overwrite-state={overwriteState} aria-label="Overwrite destinations">
        <span className="source-monitor__targets-label">Overwrite to</span>
        <Availability rule="source.video-target" subject={streamSubject}>
          <span className="source-monitor__target-control">
            <span>V</span>
            <Select
              size="sm"
              data-cut-action="source-target-video"
              data-cut-source-video-target
              data-cut-source-video-target-state={!sourceHasVideo ? 'source-unavailable' : videoTargets.length === 0 ? 'unavailable' : videoTarget ? 'targeted' : 'off'}
              aria-label="Video overwrite target"
              availability={videoAnswer}
              options={trackOptions(allVideoTracks)}
              value={videoTarget ?? ''}
              onChange={(value) => {
                if (busy) return // a placement is running: the choice waits for it
                setVideoTarget(value || null)
                setVideoTargetTouched(true)
                setNote(null)
              }}
            />
          </span>
        </Availability>
        <Availability rule="source.audio-target" subject={streamSubject}>
        {!isStill && <span className="source-monitor__target-control">
          <span>A</span>
          <Select
            size="sm"
            data-cut-action="source-target-audio"
            data-cut-source-audio-target
            data-cut-source-audio-target-state={!sourceHasAudio ? 'source-unavailable' : audioTargets.length === 0 ? 'unavailable' : audioTarget ? 'targeted' : 'off'}
            aria-label="Audio overwrite target"
            availability={audioAnswer}
            options={trackOptions(allAudioTracks)}
            value={audioTarget ?? ''}
            onChange={(value) => {
              if (busy) return
              setAudioTarget(value || null)
              setAudioTargetTouched(true)
              setNote(null)
            }}
          />
        </span>}
        </Availability>
        {isStill && (
          <TextField
            type="number"
            label="Duration"
            inline
            min={STILL_OVERWRITE_MIN_DURATION_MS / 1000}
            max={STILL_OVERWRITE_MAX_DURATION_MS / 1000}
            step="0.1"
            inputMode="decimal"
            data-cut-action="source-still-duration"
            data-cut-source-still-duration
            data-cut-source-still-duration-state={stillDurationValid ? 'valid' : 'invalid'}
            value={stillDurationInput}
            aria-label="Still overwrite duration in seconds"
            invalid={!stillDurationValid}
            errorText={stillDurationValid ? undefined : 'Enter a length from 0.1 to 3,600 seconds.'}
            help={stillDurationValid ? '0.1–3,600 seconds' : undefined}
            onChange={(event) => { setStillDurationInput(event.target.value); setNote(null) }}
          />
        )}
        <span className="source-monitor__target-status" data-cut-source-target-status role="status">
          {overwriteReason ?? (isStill ? 'Still replaces content at the playhead.' : 'Selected source range replaces content at the playhead.')}
        </span>
      </div>
      </>}

      {usesOpen && <section ref={usesBusy ? undefined : revealUses}
        className="source-monitor__uses" data-cut-source-uses aria-label={`All uses of ${asset.name}`}>
        <div className="source-monitor__uses-head">
          <strong>All uses</strong>
          {uses && <span data-cut-source-use-count>{uses.length}</span>}
        </div>
        {usesBusy && <p className="source-monitor__uses-empty" data-cut-source-uses-loading>Loading uses.</p>}
        {!usesBusy && uses?.length === 0 && <p className="source-monitor__uses-empty">Not used in a sequence yet.</p>}
        {!usesBusy && uses?.map((use) => (
          <Button
            variant="quiet"
            className="source-monitor__use"
            data-cut-action="source-monitor-use"
            data-cut-source-use={`${use.sequenceId}:${use.trackId}:${use.clipId}`}
            key={`${use.sequenceId}:${use.trackId}:${use.clipId}`}
            busy={useBusy === use.clipId ? 'quiet' : false}
            tooltip={`Open ${use.sequenceName}, ${use.trackId}, at ${formatTime(use.atMs)}`}
            onClick={() => void openUse(use)}
          >
            <span>{use.sequenceName}{use.active ? ' · current' : ''}</span>
            <span> · {use.trackId} · {formatTime(use.atMs)}</span>
          </Button>
        ))}
        {usesTruncated && <p className="source-monitor__uses-note" data-cut-source-uses-truncated>Only the first 500 matching clips were checked.</p>}
      </section>}
    </Dialog>
  )
}
