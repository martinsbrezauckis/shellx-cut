import { useCallback, useEffect, useState } from 'react'
import { TrackAuditionButton } from '../../components/TrackAuditionButton'
import { Icon } from '../../icons'
import { IconButton } from '../../ds/controls'
import { NumberField, Select } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import { runUserVerb } from '../../lib/userActionFeedback'
import { trackOrderStatus, trackReorderTargetIndex, type TrackOrderTrack } from './trackControlsModel'

// Editable audio-track gain readout -> edit.gain{track,db}. The committed value
// always reads from server truth; the local draft exists only while focused.
export function GainControl({ trackId, db, name = trackId }: { trackId: string; db: number; name?: string }) {
  // The shared number field: Enter or blur applies, Escape restores, text that is not a number (an emptied
  // field) restores the old level and sends nothing.
  const commit = useCallback(
    (next: number) => {
      if (Number.isFinite(next) && Math.round(next * 10) !== Math.round(db * 10)) {
        void runUserVerb(
          'edit.gain',
          { track: trackId, db: next, rationale: `user set ${trackId} gain to ${next.toFixed(1)} dB` },
          `Could not change the level of track ${name}.`,
        )
      }
    },
    [trackId, db, name],
  )
  return (
    <NumberField
      size="xs"
      className="tl-gain"
      data-cut-action="set-gain"
      data-cut-gain-track={trackId}
      aria-label={`Level ${name}`}
      step={0.5}
      precision={1}
      value={db}
      onMouseDown={(e) => e.stopPropagation()}
      onCommit={commit}
    />
  )
}

// Per-track audio mute is a non-destructive Track.muted flag (edit.mute), not a
// gain rewrite, so the user's gain level survives mute/unmute and reload.
export function MuteButton({ trackId, muted, name = trackId }: { trackId: string; muted: boolean; name?: string }) {
  const [draftMuted, setDraftMuted] = useState<boolean | null>(null)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    setDraftMuted(null)
    setBusy(false)
  }, [trackId, muted])
  const effectiveMuted = draftMuted ?? muted
  const toggle = useCallback(async () => {
    if (busy) return
    const next = !effectiveMuted
    setDraftMuted(next)
    setBusy(true)
    try {
      const r = await runUserVerb(
        'edit.mute',
        { track: trackId, on: next, rationale: `${next ? 'mute' : 'unmute'} track ${trackId}` },
        `Could not ${next ? 'mute' : 'unmute'} track ${trackId}.`,
      )
      if (!r?.ok) setDraftMuted(muted)
    } catch {
      setDraftMuted(muted)
    } finally {
      setBusy(false)
    }
  }, [busy, effectiveMuted, muted, trackId])
  return (
    <IconButton
      size="track"
      label={`Mute ${name}`}
      tooltip={effectiveMuted ? `Muted: click to unmute ${name}` : undefined}
      icon={<MuteIcon muted={effectiveMuted} />}
      className={`tl-mute${effectiveMuted ? ' tl-mute--on' : ''}`}
      data-cut-action="toggle-mute"
      data-cut-mute-track={trackId}
      data-cut-muted={effectiveMuted ? 'true' : undefined}
      pressed={effectiveMuted}
      busy={busy ? 'quiet' : undefined}
      onMouseDown={(e) => e.stopPropagation()}
      onClick={() => void toggle()}
    />
  )
}

export function SoloButton({ trackId, solo, name = trackId }: { trackId: string; solo: boolean; name?: string }) {
  const [draftSolo, setDraftSolo] = useState<boolean | null>(null)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    setDraftSolo(null)
    setBusy(false)
  }, [trackId, solo])
  const effectiveSolo = draftSolo ?? solo
  const toggle = useCallback(async () => {
    if (busy) return
    const next = !effectiveSolo
    setDraftSolo(next)
    setBusy(true)
    try {
      const r = await runUserVerb(
        'edit.solo',
        { track: trackId, on: next, rationale: `${next ? 'solo' : 'clear solo'} track ${trackId}` },
        `Could not ${next ? 'solo' : 'clear solo on'} track ${trackId}.`,
      )
      if (!r?.ok) setDraftSolo(solo)
    } catch {
      setDraftSolo(solo)
    } finally {
      setBusy(false)
    }
  }, [busy, effectiveSolo, solo, trackId])
  return (
    <IconButton
      size="track"
      label={`Solo ${name}`}
      tooltip={effectiveSolo ? `Soloed: click to clear solo on ${name}` : undefined}
      glyph="S"
      className={`tl-solo${effectiveSolo ? ' tl-solo--on' : ''}`}
      data-cut-action="toggle-solo"
      data-cut-solo-track={trackId}
      data-cut-soloed={effectiveSolo ? 'true' : undefined}
      pressed={effectiveSolo}
      busy={busy ? 'quiet' : undefined}
      onMouseDown={(e) => e.stopPropagation()}
      onClick={() => void toggle()}
    />
  )
}

export function TrackOrderControls({ tracks, trackId, name = trackId }: { tracks: TrackOrderTrack[]; trackId: string; name?: string }) {
  const status = trackOrderStatus(tracks, trackId)
  // At the back or the front the arrow would do nothing: greyed in place with the reason. The hooks
  // run for every track (also when there is only one: then nothing is drawn).
  const back = useControl('track-send-back', { 'track.at-back': !!status && !status.canMoveBack })
  const forward = useControl('track-bring-forward', { 'track.at-front': !!status && !status.canMoveForward })
  if (!status || status.count <= 1) return null
  const move = (direction: 'back' | 'forward') => {
    const index = trackReorderTargetIndex(tracks, trackId, direction)
    if (index == null) return
    void runUserVerb('edit.reorder_track', {
      track: trackId,
      index,
      rationale: direction === 'forward' ? `bring ${trackId} forward in the layer stack` : `send ${trackId} back in the layer stack`,
    }, `Could not move track ${name} ${direction}.`)
  }
  return (
    <span className="tl-order-controls" data-cut-track-order={trackId}>
      <IconButton
        size="track"
        label={`Send ${name} back`}
        tooltip="Send this track backward in its stack"
        icon={<Icon name="chevronUp" size={14} />}
        className="tl-order"
        data-cut-action="track-send-back"
        data-cut-track-order-direction="back"
        availability={back}
        onMouseDown={(e) => e.stopPropagation()}
        onClick={() => move('back')}
      />
      <IconButton
        size="track"
        label={`Bring ${name} forward`}
        tooltip="Bring this track forward in its stack"
        icon={<Icon name="chevronDown" size={14} />}
        className="tl-order"
        data-cut-action="track-bring-forward"
        data-cut-track-order-direction="forward"
        availability={forward}
        onMouseDown={(e) => e.stopPropagation()}
        onClick={() => move('forward')}
      />
    </span>
  )
}

export function TrackVisibilityButton({ trackId, visible, name = trackId }: { trackId: string; visible: boolean; name?: string }) {
  const toggle = useCallback(() => {
    void runUserVerb('edit.track_visible', {
      track: trackId,
      on: !visible,
      rationale: `${visible ? 'hide' : 'show'} visual track ${trackId}`,
    }, `Could not ${visible ? 'hide' : 'show'} track ${name}.`)
  }, [trackId, visible])
  return (
    <IconButton
      size="track"
      label={`Hide ${name} in the preview and export`}
      tooltip={visible ? undefined : `${name} is hidden: click to show it`}
      icon={<Icon name={visible ? 'eye' : 'redact'} size={14} />}
      className={`tl-visibility${visible ? '' : ' tl-visibility--off'}`}
      data-cut-action="toggle-track-visibility"
      data-cut-visibility-track={trackId}
      data-cut-track-visible={visible ? 'true' : 'false'}
      pressed={!visible}
      onMouseDown={(e) => e.stopPropagation()}
      onClick={toggle}
    />
  )
}

export function TrackLockButton({ trackId, locked, name = trackId }: { trackId: string; locked: boolean; name?: string }) {
  const toggle = useCallback(() => {
    void runUserVerb('edit.track_lock', {
      track: trackId,
      on: !locked,
      rationale: `${locked ? 'unlock' : 'lock'} track ${trackId}`,
    }, `Could not ${locked ? 'unlock' : 'lock'} track ${name}.`)
  }, [trackId, locked])
  return (
    <IconButton
      size="track"
      label={`Lock ${name}`}
      tooltip={locked ? `${name} is locked: click to unlock` : undefined}
      icon={<Icon name="lock" size={14} />}
      className={`tl-lock${locked ? ' tl-lock--on' : ''}`}
      data-cut-action="toggle-track-lock"
      data-cut-lock-track={trackId}
      data-cut-locked={locked || undefined}
      pressed={locked}
      onMouseDown={(e) => e.stopPropagation()}
      onClick={toggle}
    />
  )
}

const PAN_PRESETS = [
  { value: -1, label: 'L' },
  { value: -0.5, label: 'L50' },
  { value: 0, label: 'C' },
  { value: 0.5, label: 'R50' },
  { value: 1, label: 'R' },
]

function closestPanPreset(pan: number): string {
  const best = PAN_PRESETS.reduce((acc, p) => (
    Math.abs(p.value - pan) < Math.abs(acc.value - pan) ? p : acc
  ), PAN_PRESETS[2])
  return String(best.value)
}

export function PanControl({ trackId, pan, name = trackId }: { trackId: string; pan: number; name?: string }) {
  const value = Number(closestPanPreset(Number.isFinite(pan) ? pan : 0))
  const commit = useCallback(
    (next: number) => {
      if (Number.isFinite(next) && Math.round(next * 100) !== Math.round((pan ?? 0) * 100)) {
        void runUserVerb('edit.pan', {
          track: trackId,
          pan: next,
          rationale: `user set ${trackId} pan to ${next}`,
        }, `Could not change the pan of track ${name}.`)
      }
    },
    [trackId, pan, name],
  )
  return (
    <Select
      size="xs"
      fit="widest"
      className="tl-pan"
      data-cut-action="set-pan"
      data-cut-pan-track={trackId}
      aria-label={`Pan ${name}`}
      value={value}
      options={PAN_PRESETS.map((p) => ({ value: p.value, label: p.label }))}
      onMouseDown={(e) => e.stopPropagation()}
      onChange={(next) => commit(Number(next))}
    />
  )
}

// Audition one audio track stem from the timeline header. Read-only: it exports
// a temporary stem and plays it without mutating timeline state.
export function ListenButton({ trackId, revisionKey }: { trackId: string; revisionKey: string }) {
  return <TrackAuditionButton trackId={trackId} revisionKey={revisionKey} surface="timeline" />
}

function MuteIcon({ muted }: { muted: boolean }) {
  return <Icon name={muted ? 'mute' : 'volume'} size={14} />
}

export function KindIcon({ kind }: { kind: string }) {
  if (kind === 'video') return <Icon name="video" size={14} />
  if (kind === 'audio') return <Icon name="audioClip" size={14} />
  return <Icon name="captions" size={14} />
}
