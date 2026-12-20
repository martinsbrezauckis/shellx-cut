import { memo, type KeyboardEvent, type MouseEvent } from 'react'
import { clipSelectionCue } from './clipSelectionCue'
import { Icon } from '../../icons'
import { Badge, Button, IconButton } from '../../ds/controls'
import { TRACK_HEIGHT, msToPx, shortDur, type LaidItem } from './layout'
import { ruleSentence } from './timelineSentences'
import WaveformCanvas from './WaveformCanvas'
import { Hint } from '../../components/Hint'
import { useMediaUrl } from '../../lib/MediaImage'

/** Height (px) of the slim waveform strip drawn at the bottom of a VIDEO clip. */
const WAVE_VIDEO_STRIP_H = 18

type ClipGestureMode = 'move' | 'trim-l' | 'trim-r'

/** Clip markers inside the visible source range, at their offset (px) from the
 *  clip's left edge: source time -> timeline time through reverse and speed,
 *  the same map as the engine's src_off_to_tl. */
function visibleClipMarkers(item: LaidItem, zoom: number): Array<{ id: string; label: string; leftPx: number }> {
  const { markers, srcInMs, srcOutMs } = item
  if (!markers?.length || srcInMs === undefined || srcOutMs === undefined || item.freezeAtMs !== undefined) return []
  const speed = item.speed && item.speed > 0 ? item.speed : 1
  return markers
    .filter((m) => m.source_ms >= srcInMs && m.source_ms < srcOutMs)
    .map((m) => {
      const srcOff = item.reverse ? srcOutMs - m.source_ms : m.source_ms - srcInMs
      return { id: m.id, label: m.label, leftPx: msToPx(speed === 1 ? srcOff : Math.round(srcOff / speed), zoom) }
    })
}

function signedOffset(ms: number): string {
  const magnitude = Math.abs(ms)
  return `${ms < 0 ? '−' : '+'}${magnitude < 1000 ? `${magnitude} ms` : `${magnitude / 1000} s`}`
}

interface ClipViewProps {
  item: LaidItem
  zoom: number
  /** Project frame rate (a clip shorter than one frame is drawn as a marker). */
  fps?: number
  selected: boolean
  dragging: boolean
  locked?: boolean
  displayName?: string
  offline?: boolean
  changed?: boolean
  relinking?: boolean
  onClipDown: (e: MouseEvent, item: LaidItem, mode: ClipGestureMode) => void
  onRelinkAsset: (assetId: string) => Promise<boolean>
  /** Asset thumbnail strip (url + the asset's full duration) → "frames in the
   *  time bar". Present only for video clips whose asset has a built filmstrip. */
  filmstrip?: { url: string; assetDurMs: number }
  /** WINDOWED (zoom) thumbnails: a denser tile covering just the SOURCE window
   *  [startMs,endMs] of this clip that is currently visible — overlaid on top of
   *  the base strip when zoomed in, so each frame stays sharp instead of being
   *  stretched. Computed at the Timeline level (bounded by the viewport).
   *  Absent at overview zoom (the base strip suffices). */
  windowed?: { url: string; startMs: number; endMs: number }
}

const ClipView = memo(function ClipView({ item, zoom, fps = 30, selected, dragging, locked = false, displayName, offline = false, changed = false, relinking = false, onClipDown, onRelinkAsset, filmstrip, windowed }: ClipViewProps) {
  const filmstripUrl = useMediaUrl(filmstrip?.url)
  const windowedUrl = useMediaUrl(windowed?.url)
  const left = msToPx(item.startMs, zoom)
  const width = Math.max(2, msToPx(item.durMs, zoom))
  const label = displayName ?? item.label
  if (item.kind === 'gap') {
    // Gaps are content, not absence: hatched, hover shows duration.
    return (
      <Hint as="div"
        className="tl-gap"
        style={{ left, width }}
        tip={`Gap ${shortDur(item.durMs)}`}
        data-cut-gap={item.id}
      />
    )
  }
  const wide = width >= 60
  // PiP tooltip: normalized geometry as the agent would have set it.
  const pipTitle = item.transform
    ? `PiP ${Math.round(item.transform.scale * 100)}% @ (${item.transform.x.toFixed(2)}, ${item.transform.y.toFixed(2)})`
    : undefined
  const offsets = item.syncOffsets ?? []
  const showDuration = wide && (offsets.length === 0 || width >= 112)
  const syncTip = offsets.length
    ? ` · Out of sync: ${offsets.map(({ partner, ms }) => `${signedOffset(ms)} with linked clip ${partner}`).join(', ')}`
    : ''
  const clipTitle = `${label} · ${shortDur(item.durMs)}${pipTitle ? ` · ${pipTitle}` : ''}${offline ? ' · Source file missing' : changed ? ' · Changed on disk' : ''}${syncTip}`
  const selectionCue = clipSelectionCue(selected)
  const openKeyboardMenu = (event: KeyboardEvent<HTMLDivElement>) => {
    // Enter on the focused clip selects it (Ctrl/Cmd adds, as with the mouse). Space is NOT
    // bound here: it stays Play everywhere. The timeline owns the selection rule and listens.
    if (event.key === 'Enter' && event.target === event.currentTarget) {
      event.preventDefault()
      event.currentTarget.dispatchEvent(new CustomEvent('cut:clip-key-select', {
        bubbles: true,
        detail: { id: item.id, ctrlKey: event.ctrlKey, metaKey: event.metaKey },
      }))
      return
    }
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
  // A media clip shorter than one frame (made before edits were held to the
  // frame grid) would be a hair line nobody can see or grab: draw it as a
  // marker that can be selected and deleted.
  const subFrame = item.kind !== 'caption' && item.durMs * fps < 1000
  if (subFrame) {
    const frameMs = (1000 / fps).toFixed(1)
    return (
      <Hint as="div"
        className={['tl-clip', `tl-clip--${item.kind}`, 'tl-clip--subframe', selected ? 'tl-clip--selected' : ''].join(' ')}
        style={{ left }}
        tip={`Clip shorter than one frame: ${item.durMs} ms (one frame is ${frameMs} ms at ${fps} fps). ${selectionCue} Select it and press Delete to remove it.${syncTip}`}
        data-cut-action="clip"
        data-cut-clip={item.id}
        data-cut-clip-selected={selected ? 'true' : 'false'}
        data-cut-subframe="true"
        data-cut-locked={locked || undefined}
        tabIndex={0}
        role="group"
        aria-label={`${label}: clip shorter than one frame. ${selectionCue}${syncTip}`}
        onMouseDown={(e) => onClipDown(e, item, 'move')}
        onKeyDown={openKeyboardMenu}
      >
        <span className="tl-clip-subframe-mark" aria-hidden="true">!</span>
      </Hint>
    )
  }
  return (
    <Hint as="div"
      className={[
        'tl-clip ds-focusable ds-focusable--inset',
        `tl-clip--${item.kind}`,
        item.isImage ? 'tl-clip--image' : '',
        item.motionLink ? 'tl-clip--motion' : '',
        selected ? 'tl-clip--selected' : '',
        dragging ? 'tl-clip--dragging' : '',
        locked ? 'tl-clip--locked' : '',
        offline ? 'tl-clip--offline' : '',
        changed ? 'tl-clip--changed' : '',
      ].join(' ')}
      style={{ left, width }}
      tip={`${clipTitle} · ${selectionCue}${locked ? ` · ${ruleSentence('track.locked')}` : ''}`}
      data-cut-action="clip"
      data-cut-clip={item.id}
      data-cut-clip-selected={selected ? 'true' : 'false'}
      data-cut-locked={locked || undefined}
      data-cut-offline-asset={offline ? item.asset : undefined}
      data-cut-changed-asset={changed ? item.asset : undefined}
      tabIndex={0}
      role="group"
      aria-label={`${label}. ${selectionCue} Press Shift+F10 for the clip menu.${syncTip}`}
      aria-keyshortcuts="Shift+F10 ContextMenu"
      onMouseDown={(e) => onClipDown(e, item, 'move')}
      onKeyDown={openKeyboardMenu}
    >
      {/* Thumbnail filmstrip ("frames in the time bar"): the asset's strip,
          sliced to THIS clip's [src_in, src_out] and stretched to the clip width.
          The strip covers [0, assetDur] linearly, so source ms → strip x is the
          fraction t/assetDur. A dark gradient layers over it for label legibility.
          Video clips only; pointer-events none so clip gestures are unaffected. */}
      {!offline && !changed && item.kind === 'video' && filmstrip && filmstripUrl && item.srcInMs !== undefined && item.srcOutMs !== undefined && (() => {
        if (item.isImage) {
          // Still image: tile the single thumbnail across the clip width (no
          // time-slicing) so the picture is visible end-to-end.
          return (
            <div
              className="tl-clip-film"
              data-cut-clip-film={item.id}
              style={{
                backgroundImage: `linear-gradient(var(--tl-film-shade), var(--tl-film-shade)), url(${filmstripUrl})`,
                backgroundSize: `100% 100%, auto 100%`,
                backgroundPosition: `0 0, left center`,
                backgroundRepeat: `no-repeat, repeat-x`,
              }}
            />
          )
        }
        const span = Math.max(1, item.srcOutMs - item.srcInMs)
        const scaledW = width * (filmstrip.assetDurMs / span)
        const posX = -width * (item.srcInMs / span)
        return (
          <div
            className="tl-clip-film"
            data-cut-clip-film={item.id}
            style={{
              backgroundImage: `linear-gradient(var(--tl-film-shade), var(--tl-film-shade)), url(${filmstripUrl})`,
              backgroundSize: `100% 100%, ${scaledW}px 100%`,
              backgroundPosition: `0 0, ${posX}px 0`,
              backgroundRepeat: 'no-repeat, no-repeat',
            }}
          />
        )
      })()}
      {/* WINDOWED (zoom) overlay: a denser tile for the visible SOURCE sub-range,
          laid OVER the base strip so zoomed-in frames stay sharp instead of
          stretching. The tile already IS exactly [windowed.startMs, endMs], so we
          just position it over the matching sub-rect of the clip (source span →
          full width) and stretch it 100%×100%. Off when at overview zoom. */}
      {!offline && !changed && item.kind === 'video' && !item.isImage && windowed && windowedUrl && item.srcInMs !== undefined && item.srcOutMs !== undefined && (() => {
        const span = Math.max(1, item.srcOutMs - item.srcInMs)
        const leftPx = width * ((windowed.startMs - item.srcInMs) / span)
        const wPx = width * ((windowed.endMs - windowed.startMs) / span)
        if (wPx < 1) return null
        return (
          <div
            className="tl-clip-film tl-clip-film--zoom"
            data-cut-clip-zoom={item.id}
            style={{
              left: leftPx,
              width: wPx,
              backgroundImage: `linear-gradient(var(--tl-film-shade), var(--tl-film-shade)), url(${windowedUrl})`,
              backgroundSize: `100% 100%, 100% 100%`,
              backgroundPosition: `0 0, 0 0`,
              backgroundRepeat: 'no-repeat, no-repeat',
            }}
          />
        )
      })()}
      {/* Audio waveform overlay (workspace contract v1): a centered peak trace behind the
          clip label, drawn from media.waveform peaks sliced to this clip's
          source range. Audio clips only (video/caption clips have no audio
          stream to draw). Loads async + cached per asset; renders nothing until
          peaks arrive (the flat clip body is the loading state) and nothing for
          an asset with no audio (getWaveform resolves null). Display-only,
          pointer-events none — the clip's own gestures are unaffected. */}
      {!offline && !changed && item.kind === 'audio' && item.asset && item.srcInMs !== undefined && item.srcOutMs !== undefined && (
        <WaveformCanvas
          asset={item.asset}
          srcInMs={item.srcInMs}
          srcOutMs={item.srcOutMs}
          width={width}
          height={TRACK_HEIGHT.audio - 6}
          selected={selected}
        />
      )}
      {/* VIDEO-clip audio waveform: talking-head / screen-rec audio
          is muxed into the VIDEO clip, so there's no separate audio clip to draw
          on — the user saw "no waveform". Draw a slim strip pinned to the clip
          BOTTOM (over the filmstrip). getWaveform returns null for a SILENT clip
          (b-roll), so the strip self-hides via data-wave. Not images. */}
      {!offline && !changed && item.kind === 'video' && !item.isImage && item.asset && item.srcInMs !== undefined && item.srcOutMs !== undefined && (
        <WaveformCanvas
          asset={item.asset}
          srcInMs={item.srcInMs}
          srcOutMs={item.srcOutMs}
          width={width}
          height={WAVE_VIDEO_STRIP_H}
          selected={selected}
          bottom
        />
      )}
      {offline && item.asset && (
        <span className="tl-clip-offline" data-cut-timeline-offline={item.id}>
          <Icon name="warning" size={14} />
          {wide && <span className="tl-clip-offline__label">Source missing</span>}
          {wide ? (
            <Button
              className="tl-clip-offline__relink"
              variant="secondary"
              size="sm"
              icon={<Icon name="link" size={14} />}
              busy={relinking}
              data-cut-action="timeline-relink-offline"
              data-cut-timeline-relink={item.asset}
              aria-label={`Relink missing source ${label}`}
              tooltip={`Relink missing source ${label}`}
              onMouseDown={(event) => event.stopPropagation()}
              onClick={(event) => {
                event.stopPropagation()
                void onRelinkAsset(item.asset!)
              }}
            >{relinking ? 'Relinking' : 'Relink'}</Button>
          ) : (
            <IconButton
              className="tl-clip-offline__relink"
              size="xs"
              label={`Relink missing source ${label}`}
              icon={<Icon name="link" size={14} />}
              busy={relinking}
              data-cut-action="timeline-relink-offline"
              data-cut-timeline-relink={item.asset}
              onMouseDown={(event) => event.stopPropagation()}
              onClick={(event) => {
                event.stopPropagation()
                void onRelinkAsset(item.asset!)
              }}
            />
          )}
        </span>
      )}
      {changed && !offline && item.asset && <span className="tl-clip-offline tl-clip-changed" data-cut-timeline-changed={item.id}>
        <Icon name="warning" size={14} />
        {wide && <span className="tl-clip-offline__label">Changed on disk</span>}
        {wide ? <Button className="tl-clip-offline__relink" variant="secondary" size="sm" busy={relinking}
          data-cut-action="timeline-relink-offline" data-cut-timeline-relink-changed={item.asset}
          aria-label={`Relink changed source ${label}`} onMouseDown={(event) => event.stopPropagation()}
          onClick={(event) => { event.stopPropagation(); void onRelinkAsset(item.asset!) }}>Relink</Button>
          : <IconButton className="tl-clip-offline__relink" size="xs" icon={<Icon name="link" size={14} />}
            label={`Relink changed source ${label}`} busy={relinking} data-cut-action="timeline-relink-offline"
            data-cut-timeline-relink-changed={item.asset} onMouseDown={(event) => event.stopPropagation()}
            onClick={(event) => { event.stopPropagation(); void onRelinkAsset(item.asset!) }} />}
      </span>}
      {/* fade corner triangles (edit.fade): width = ramp length in time-px,
          clamped to the clip (renderer clamps long fades the same way) */}
      {item.fade && item.fade.in_ms > 0 && (
        <Hint
          className="tl-fade tl-fade--in"
          data-cut-fade-in={item.id}
          style={{ width: Math.min(width, msToPx(item.fade.in_ms, zoom)) }}
          tip={`fade in ${shortDur(item.fade.in_ms)} (${item.fade.kind})`}
        />
      )}
      {item.fade && item.fade.out_ms > 0 && (
        <Hint
          className="tl-fade tl-fade--out"
          data-cut-fade-out={item.id}
          style={{ width: Math.min(width, msToPx(item.fade.out_ms, zoom)) }}
          tip={`fade out ${shortDur(item.fade.out_ms)} (${item.fade.kind})`}
        />
      )}
      {/* still-image clip: photo glyph — distinct from motion video at a glance */}
      {wide && !offline && !changed && item.isImage && (
        <Icon name="image" size={14} className="tl-photo-icon" />
      )}
      {offsets.length > 0 && <span className="tl-sync-offset">
        <Badge status="error" dot={false} data-cut-sync-offset={item.id}>
          {wide ? signedOffset(offsets[0].ms) : '!'}{wide && offsets.length > 1 ? ' …' : ''}
        </Badge>
      </span>}
      {wide && !offline && !changed && <span className="tl-clip-name">{label}</span>}
      {/* overlay geometry badge (edit.transform) — small, never a status color */}
      {item.transform && (
        <Hint className="tl-pip-badge" data-cut-pip={item.id} tip={pipTitle}>PiP</Hint>
      )}
      {item.motionLink && (
        <Hint
          className={`tl-motion-badge tl-motion-badge--${item.motionLink.state}`}
          data-cut-motion-link={item.id}
          data-cut-motion-state={item.motionLink.state}
          tip={`Linked ShellX Motion: ${item.motionLink.state}`}
        >M</Hint>
      )}
      {/* speed badge (edit.speed) — shows the retime factor on sped clips; the
          clip is ALREADY drawn at its real (post-speed) timeline width. */}
      {item.speed && (
        <Hint
          className="tl-speed-badge"
          data-cut-speed-badge={item.id}
          tip={`${item.speed}× speed${item.speed > 1 ? ' (faster)' : ' (slow motion)'}`}
        >
          {item.speed}×
        </Hint>
      )}
      {/* grade badge (edit.grade) — marks clips carrying a non-identity color
          grade so users can see at a glance which clips are graded. */}
      {item.graded && (
        <Hint className="tl-grade-badge" data-cut-grade-badge={item.id} tip="Color grade applied">
          ◐
        </Hint>
      )}
      {showDuration && !offline && !changed && <span className="tl-clip-dur">{shortDur(item.durMs)}</span>}
      {/* Crossfade overlap wedge (edit.crossfade, xfade_in_ms > 0): a bracket
          at the clip's START showing the dissolve overlap with the LEFT
          neighbour. Width = overlap in time-px; the timeline is SHORTER by
          this amount (the overlap is shared). Quiet blue (position/edit accent
          — the crossfade is an edit, not a status). pointer-events none. */}
      {item.xfadeInMs && item.xfadeInMs > 0 && (
        <Hint
          className="tl-xfade"
          data-cut-xfade={item.id}
          data-cut-xfade-ms={item.xfadeInMs}
          style={{ width: Math.min(width, msToPx(item.xfadeInMs, zoom)) }}
          tip={`crossfade ${shortDur(item.xfadeInMs)} (overlap with the previous clip)`}
        />
      )}
      {/* Clip markers (recording markers of the take, kept in SOURCE time):
          a thin tick with the label as its tooltip. No handlers of its own, so
          a press on it reaches the clip (select/move) through the bubble; drawn
          before the trim zones so those stay on top at the clip edges. */}
      {visibleClipMarkers(item, zoom).map((m) => (
        <Hint
          key={m.id}
          className="tl-clip-marker"
          data-cut-clip-marker={m.id}
          role="img"
          aria-label={m.label}
          style={{ left: m.leftPx }}
          tip={m.label}
          describe={false}
        />
      ))}
      {/* Trim zones: 9px hit area overhanging 3px outward, per-side cursors
          (timeline behavior contract). AV clips → edit.trim; caption clips → captions
          .set_range; captions are draggable and trimmable. */}
      {/* A locked clip has no trim handles (they are part of the thing and it cannot be trimmed);
          the press that tries it is refused in words by the timeline. */}
      {!locked && (
        <>
          <div className="tl-trim tl-trim--l" data-cut-trim={`${item.id}:l`}
            onMouseDown={(e) => onClipDown(e, item, 'trim-l')} />
          <div className="tl-trim tl-trim--r" data-cut-trim={`${item.id}:r`}
            onMouseDown={(e) => onClipDown(e, item, 'trim-r')} />
        </>
      )}
    </Hint>
  )
})

export default ClipView
