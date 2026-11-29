// panels/Mixer/MixerStrip — one audio track's strip: name, level readout and meter,
// the level fader, pan, Listen / Mute / Solo and the source-loudness measurement.
//
// Role: the strip owns only its own controls (and their greying hooks, which cannot
// be called inside the Mixer's map); the Mixer owns every verb and every draft. A
// strip is drawn for EVERY audio track, empty or not (a track the person just added
// must appear where they look for it). Mute and Solo never grey for the moment the
// engine answers (a second click is ignored while it runs); Measure greys with its
// reason (no source file, or another track is being measured) and shows its own busy.

import { TrackAuditionButton } from '../../components/TrackAuditionButton'
import { Badge, Button, IconButton } from '../../ds/controls'
import { Slider } from '../../ds/inputs'
import type { Track } from '../../lib/client'
import { useControl } from '../../lib/availability'
import { StripMeter } from './StripMeter'
import { HintBadge } from '../../components/Hint'

export interface StripLoudness {
  /** The first source asset of the track, null when there is nothing to measure. */
  asset: string | null
  sourceName: string | null
  reading: { asset: string; integrated_lufs: number; target_lufs: number } | null
  /** This track is being measured. */
  measuring: boolean
  /** Another track is being measured. */
  otherMeasuring: boolean
}

export interface MixerStripProps {
  track: Track
  db: number
  pan: number
  muted: boolean
  soloed: boolean
  muteBusy: boolean
  soloBusy: boolean
  audible: boolean
  channels: Float32Array[] | null
  sampleRate: number
  getTimeMs: () => number
  revisionKey: string
  loudness: StripLoudness
  onGainDraft: (db: number) => void
  onGainCommit: (db: number) => void
  onPanDraft: (pan: number) => void
  onPanCommit: (pan: number) => void
  onToggleMute: () => void
  onToggleSolo: () => void
  onMeasure: () => void
}

const MIN_DB = -60
const MAX_DB = 12

const panLabel = (pan: number) => (pan === 0 ? 'C' : pan > 0 ? `R${Math.round(pan * 100)}` : `L${Math.round(-pan * 100)}`)

export function MixerStrip({
  track: t, db, pan, muted, soloed, muteBusy, soloBusy, audible, channels, sampleRate, getTimeMs, revisionKey, loudness,
  onGainDraft, onGainCommit, onPanDraft, onPanCommit, onToggleMute, onToggleSolo, onMeasure,
}: MixerStripProps) {
  const { asset, sourceName, reading, measuring, otherMeasuring } = loudness
  const measure = useControl('verify-loudness', {
    'preview.measure-running': otherMeasuring,
    'preview.track-no-source': !asset,
  })
  const sourceGap = reading ? reading.integrated_lufs - reading.target_lufs : null
  const sourceWithin = sourceGap != null && Math.abs(sourceGap) <= 1
  return (
    <div
      className={`mx-strip${muted ? ' mx-strip--muted' : ''}${soloed ? ' mx-strip--solo' : ''}`}
      data-cut-mixer-track={t.id}
      data-cut-muted={muted || undefined}
      data-cut-solo={soloed || undefined}
    >
      <div className="mx-strip-head">
        <span className="mx-kind" aria-hidden="true">♪</span>
        <span className="mx-name">{t.id}</span>
        <span className="mx-dbval" data-cut-mixer-db={t.id}>{db.toFixed(1)} dB</span>
        <StripMeter channels={channels} sampleRate={sampleRate} getTimeMs={getTimeMs} active={audible} />
      </div>
      <Slider
        className="mx-fader"
        data-cut-mixer-fader={t.id}
        aria-label={`${t.id} level`}
        min={MIN_DB}
        max={MAX_DB}
        step={0.5}
        value={Math.max(MIN_DB, Math.min(MAX_DB, db))}
        defaultValue={0}
        // The shared Slider also asks for the text of a second value a single slider does not have: stay total (NEEDS.md).
        formatValue={(n) => (Number.isFinite(n) ? `${n.toFixed(1)} dB` : '')}
        onChange={onGainDraft}
        onCommit={onGainCommit}
      />
      {/* Pan / balance (edit.pan): L...C...R, non-destructive Track.pan flag. Center = unity mix; double-click recenters. */}
      <div className="mx-pan" data-cut-mixer-pan-row={t.id}>
        <span className="mx-pan-edge" aria-hidden="true">L</span>
        <Slider
          className="mx-pan-slider"
          data-cut-mixer-pan={t.id}
          aria-label={`${t.id} pan`}
          min={-1}
          max={1}
          step={0.05}
          origin={0}
          value={pan}
          defaultValue={0}
          formatValue={panLabel}
          onChange={onPanDraft}
          onCommit={onPanCommit}
        />
        <span className="mx-pan-edge" aria-hidden="true">R</span>
        <span className="mx-pan-val" data-cut-mixer-pan-val={t.id}>{panLabel(pan)}</span>
      </div>
      <div className="mx-btns">
        <TrackAuditionButton trackId={t.id} revisionKey={revisionKey} surface="mixer" />
        <IconButton
          glyph="M"
          size="sm"
          label={`Mute ${t.id}`}
          tooltip={muted ? `Unmute ${t.id}` : `Mute ${t.id}`}
          data-cut-mixer-mute={t.id}
          pressed={muted}
          busy={muteBusy ? 'quiet' : undefined}
          onClick={onToggleMute}
        />
        <IconButton
          glyph="S"
          size="sm"
          className="mx-btn--solo"
          label={`Solo ${t.id}`}
          tooltip={soloed ? `Clear solo on ${t.id}` : `Solo ${t.id} (silence the other tracks)`}
          data-cut-mixer-solo={t.id}
          pressed={soloed}
          busy={soloBusy ? 'quiet' : undefined}
          onClick={onToggleSolo}
        />
      </div>
      {/* verify.loudness measures the first source asset, not the edited stem. */}
      <div className="mx-loud" data-cut-mixer-loud={t.id}>
        <Button
          size="sm"
          data-cut-action="verify-loudness"
          data-cut-mixer-loud-measure={t.id}
          tooltip={asset ? `Measure first source file ${sourceName} on ${t.id}; edited-track loudness is not measured` : undefined}
          busy={measuring}
          availability={measure}
          onClick={onMeasure}
        >
          {measuring ? 'Measuring' : 'Measure source LUFS'}
        </Button>
        {reading ? (
          <HintBadge
            status={sourceWithin ? 'success' : 'review'}
            data-cut-mixer-loudness-lufs={t.id}
            data-cut-loudness-scope="source"
            data-cut-loudness-asset={reading.asset}
            data-cut-loudness-source-lufs={reading.integrated_lufs.toFixed(1)}
            data-cut-loudness-lufs={reading.integrated_lufs.toFixed(1)}
            data-cut-loudness-source-within={sourceWithin ? 'true' : 'false'}
            tip={`Source ${sourceName ?? reading.asset} · whole file, before timeline edits · target ${reading.target_lufs} LUFS`}
          >
            {sourceName ?? reading.asset}: {reading.integrated_lufs.toFixed(1)} LUFS source
            {sourceGap != null && (
              <span className="mx-loud-gap">
                {sourceGap >= 0 ? '+' : ''}
                {sourceGap.toFixed(1)} LU to target
              </span>
            )}
          </HintBadge>
        ) : (
          <Badge data-cut-mixer-loudness-lufs={t.id} data-cut-loudness-lufs="">— LUFS</Badge>
        )}
      </div>
    </div>
  )
}
