import { memo, type KeyboardEvent, type MouseEvent } from 'react'
import type { Clip, Track, WindowThumbs } from '../../lib/client'
import { Icon } from '../../icons'
import { IconButton } from '../../ds/controls'
import { useOfflineMedia } from '../../app/OfflineMediaContext'
import { msToPx, TRACK_HEIGHT, type LaidItem, type Seam } from './layout'
import ClipView from './ClipView'
import DuckStrip from './DuckStrip'
import TimelineSeamHandles from './TimelineSeamHandles'
import TimelineVolumeAutomationLane from './TimelineVolumeAutomationLane'
import {
  GainControl,
  KindIcon,
  ListenButton,
  MuteButton,
  PanControl,
  SoloButton,
  TrackLockButton,
  TrackOrderControls,
  TrackVisibilityButton,
} from './TrackControls'
import { trackPresentation } from './trackControlsModel'
import { trackDisplayName } from './trackNames'
import type { CameraTake } from '../Inspector/cameraSectionModel'
import { VoiceoverTrackControl } from './VoiceoverTrackControl'
import { Hint } from '../../components/Hint'

type ClipGestureMode = 'move' | 'trim-l' | 'trim-r'
type MediaClip = Extract<Clip, { asset: string }>

interface TimelineTrackGhost {
  trackId: string
  srcTrackId: string
  startMs: number
  durMs: number
}

interface TimelineTrackRowProps {
  track: Track
  tracks: Track[]
  recordings?: CameraTake[]
  items: LaidItem[]
  groupStart: boolean
  isDrop: boolean
  dropInvalid: boolean
  baseVideoId: string | undefined
  contentW: number
  zoom: number
  /** Project frame rate: a clip shorter than one frame is drawn as a marker. */
  fps: number
  selectedClipIds: string[]
  draggingClipId: string | null
  filmstrips: Map<string, { url: string; assetDurMs: number }>
  windowedTiles: Map<string, WindowThumbs>
  assetLabels: ReadonlyMap<string, string>
  seams: Seam[]
  activeSeam: Seam | null
  ghost: TimelineTrackGhost | null
  auditionRevisionKey: string
  playheadMs: number
  projectRevision: string
  exportRange: [number, number] | null
  onLaneDown: (e: MouseEvent<HTMLDivElement>) => void
  onClipDown: (e: MouseEvent, item: LaidItem, mode: ClipGestureMode) => void
  onSeamDown: (e: MouseEvent<HTMLButtonElement>, seam: Seam) => void
  onOpenTrackMenu: (trackId: string, x: number, y: number) => void
}

const TimelineTrackRow = memo(function TimelineTrackRow({
  track,
  tracks,
  recordings,
  items,
  groupStart,
  isDrop,
  dropInvalid,
  baseVideoId,
  contentW,
  zoom,
  fps,
  selectedClipIds,
  draggingClipId,
  filmstrips,
  windowedTiles,
  assetLabels,
  seams,
  activeSeam,
  ghost,
  auditionRevisionKey,
  playheadMs,
  projectRevision,
  exportRange,
  onLaneDown,
  onClipDown,
  onSeamDown,
  onOpenTrackMenu,
}: TimelineTrackRowProps) {
  const { offlineAssetIds, changedAssetIds, relinkAsset, relinkingAssetId } = useOfflineMedia()
  const dropCls = isDrop ? (dropInvalid ? ' tl-track--drop-bad' : ' tl-track--drop-ok') : ''
  const presentation = trackPresentation(track, recordings)
  // The short header name (V1, A1, a name the project stores wins); the id stays in the data-cut-* attributes.
  const name = trackDisplayName(track, tracks, presentation.camera)
  const visible = track.visible !== false
  const locked = !!track.locked
  const selectedAudioItem = track.kind === 'audio'
    ? items.find((item) => item.kind === 'audio' && selectedClipIds.includes(item.id))
    : undefined
  const selectedAudioClip = selectedAudioItem
    ? track.clips.find((clip): clip is MediaClip => 'id' in clip && 'asset' in clip && clip.id === selectedAudioItem.id)
    : undefined
  const openKeyboardMenu = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'ContextMenu' && !(event.shiftKey && event.key === 'F10')) return
    event.preventDefault()
    const rect = event.currentTarget.getBoundingClientRect()
    event.currentTarget.dispatchEvent(new globalThis.MouseEvent('contextmenu', {
      bubbles: true,
      cancelable: true,
      clientX: rect.left + Math.min(24, rect.width / 2),
      clientY: rect.top + Math.min(18, rect.height / 2),
    }))
  }
  return (
    <div
      className={`tl-track tl-track--${track.kind}${groupStart ? ' tl-track--group-start' : ''}${visible ? '' : ' tl-track--hidden'}${locked ? ' tl-track--locked' : ''}${dropCls}`}
      style={{ height: TRACK_HEIGHT[track.kind] ?? 40 }}
      data-cut-track={track.id}
      data-cut-track-visible={visible ? 'true' : 'false'}
      data-cut-track-locked={locked ? 'true' : 'false'}
      data-cut-locked={locked || undefined}
      data-cut-drop={isDrop ? (dropInvalid ? 'bad' : 'ok') : undefined}
    >
      <div
        className="tl-track-head"
        data-cut-track-kind={track.kind}
        data-cut-track-header={track.id}
        data-cut-action="track-ctx"
        tabIndex={0}
        role="group"
        aria-label={`${name} track menu`}
        aria-keyshortcuts="Shift+F10 ContextMenu"
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={openKeyboardMenu}
      >
        <span className="tl-track-meta">
          <span className="tl-kind-icon">{presentation.camera ? <Icon name="webcam" size={14} /> : <KindIcon kind={track.kind} />}</span>
          <Hint className="tl-track-name" tip={`${name} (${track.id})`}>{name}</Hint>
          {track.kind === 'video' && track.id !== baseVideoId && !presentation.camera && (
            <span className="tl-overlay-tag" data-cut-overlay-track={track.id}>overlay</span>
          )}
          {track.kind === 'audio' && <TrackLockButton trackId={track.id} locked={locked} name={name} />}
        </span>
        <span className="tl-track-actions">
          {(track.kind === 'video' || track.kind === 'caption') && (
            <TrackVisibilityButton trackId={track.id} visible={visible} name={name} />
          )}
          {track.kind === 'video' && <TrackOrderControls tracks={tracks} trackId={track.id} name={name} />}
          {track.kind === 'audio' && (
            <>
            <MuteButton trackId={track.id} muted={!!track.muted} name={name} />
            <SoloButton trackId={track.id} solo={!!track.solo} name={name} />
            <VoiceoverTrackControl
              trackId={track.id}
              name={name}
              locked={locked}
              projectRevision={projectRevision}
              playheadMs={playheadMs}
              exportRange={exportRange}
            />
            </>
          )}
          {track.kind === 'audio' && (
            <>
            <ListenButton trackId={track.id} revisionKey={auditionRevisionKey} />
            <PanControl trackId={track.id} pan={track.pan ?? 0} name={name} />
            <GainControl trackId={track.id} db={track.gain_db ?? 0} name={name} />
            </>
          )}
          {track.kind !== 'audio' && <TrackLockButton trackId={track.id} locked={locked} name={name} />}
          <IconButton
            size="track"
            label={`More actions for track ${name}`}
            icon={<Icon name="moreV" size={14} />}
            className="tl-track-menu-trigger"
            data-cut-track-menu-button={track.id}
            aria-haspopup="menu"
            onMouseDown={(event) => event.stopPropagation()}
            onClick={(event) => {
              const rect = event.currentTarget.getBoundingClientRect()
              onOpenTrackMenu(track.id, rect.right, rect.bottom + 2)
            }}
          />
        </span>
      </div>
      <div className="tl-lane" style={{ width: contentW }} onMouseDown={onLaneDown} data-cut-locked={locked || undefined}>
        {items.map((it) => (
          <ClipView
            key={it.id}
            item={it}
            zoom={zoom}
            fps={fps}
            selected={selectedClipIds.includes(it.id)}
            dragging={draggingClipId === it.id}
            locked={locked}
            displayName={it.asset ? assetLabels.get(it.asset) : undefined}
            offline={!!it.asset && offlineAssetIds.has(it.asset)}
            changed={!!it.asset && changedAssetIds.has(it.asset)}
            relinking={!!it.asset && relinkingAssetId === it.asset}
            filmstrip={it.asset ? filmstrips.get(it.asset) : undefined}
            windowed={windowedTiles.get(it.id)}
            onClipDown={onClipDown}
            onRelinkAsset={relinkAsset}
          />
        ))}
        {track.kind === 'audio' &&
          (track.gain_windows ?? []).map((w, i) => (
            <DuckStrip key={`${w.range_ms[0]}:${i}`} w={w} zoom={zoom} />
          ))}
        {selectedAudioItem && selectedAudioClip && (
          <TimelineVolumeAutomationLane
            item={selectedAudioItem}
            clip={selectedAudioClip}
            playheadMs={playheadMs}
            projectRevision={projectRevision}
            locked={locked}
            zoom={zoom}
          />
        )}
        <TimelineSeamHandles
          trackName={name}
          locked={locked}
          seams={seams}
          activeSeam={activeSeam}
          zoom={zoom}
          onSeamDown={onSeamDown}
        />
        {ghost && ghost.trackId === track.id && (
          <div
            className="tl-ghost"
            data-cut-ghost
            data-cut-ghost-moved={ghost.trackId !== ghost.srcTrackId || undefined}
            style={{ left: msToPx(ghost.startMs, zoom), width: Math.max(2, msToPx(ghost.durMs, zoom)) }}
          />
        )}
      </div>
    </div>
  )
})

export default TimelineTrackRow
