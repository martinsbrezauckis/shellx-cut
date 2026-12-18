import type { MouseEvent } from 'react'
import { RulerGuide, RulerPin } from '../../ds/controls'
import type { Comment, Marker, Project } from '../../lib/client'
import { MARKER_COLOR_SWATCH } from '../../lib/clientModel'
import { resolveCommentTime } from '../../lib/commentAnchors'
import { markerClass, msToPx, RAIL_W, timecode, type RulerTick } from './layout'
import { Hint } from '../../components/Hint'

interface TimelineRulerProps {
  innerW: number
  contentW: number
  zoom: number
  ticks: RulerTick[]
  markers: Marker[]
  comments: Comment[]
  project: Project | null
  markerMenuId?: string
  markerGhost: { id: string; atMs: number } | null
  onRulerRangeDown: (e: MouseEvent<HTMLDivElement>) => void
  onMarkerDown: (e: MouseEvent<HTMLButtonElement>, marker: Marker) => void
  onMarkerContextMenu: (e: MouseEvent<HTMLButtonElement>, marker: Marker) => void
  onSeek: (atMs: number) => void
  onOpenComment: (id: string) => void
}

/** Sticky time ruler: ticks, marker triangles, review pins, and marker ghost. */
export default function TimelineRuler({
  innerW,
  contentW,
  zoom,
  ticks,
  markers,
  comments,
  project,
  markerGhost,
  markerMenuId,
  onRulerRangeDown,
  onMarkerDown,
  onMarkerContextMenu,
  onSeek,
  onOpenComment,
}: TimelineRulerProps) {
  return (
    <Hint as="div" className="tl-ruler" style={{ width: innerW }} data-cut-action="ruler" data-cut-ruler tip="Click to seek · drag to select a range for export" onMouseDown={onRulerRangeDown}>
      <div className="tl-ruler-corner" onMouseDown={(e) => e.stopPropagation()} />
      <div className="tl-ruler-content" style={{ left: RAIL_W, width: contentW }}>
        {ticks.map((t) => (
          <div key={t.ms} className={`tl-tick ${t.major ? 'tl-tick--major' : 'tl-tick--minor'}`} style={{ left: msToPx(t.ms, zoom) }}>
            {t.label && <span className="tl-tick-label">{t.label}</span>}
          </div>
        ))}
        {markers.map((m) => {
          const cls = markerClass(m)
          const left = msToPx(m.at_ms, zoom)
          const label = m.label + (m.note ? ` · ${m.note}` : '')
          if (cls !== 'plain') return (
            <RulerGuide key={m.id} kind={cls} style={{ left }} tooltip={label}
              data-cut-marker={m.id}
              data-cut-action="timeline-marker"
              data-cut-marker-class={cls}
              data-cut-marker-color={m.color ?? 'default'} />
          )
          const openMenu = (button: HTMLButtonElement) => {
            const rect = button.getBoundingClientRect()
            button.dispatchEvent(new globalThis.MouseEvent('contextmenu', {
              bubbles: true, cancelable: true,
              clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
            }))
          }
          return (
            <RulerPin
              key={m.id}
              kind="marker"
              dragging={markerGhost?.id === m.id}
              style={{ left, borderTopColor: m.color && MARKER_COLOR_SWATCH[m.color] }}
              tooltip={`${label} — drag to move`}
              data-cut-marker={m.id}
              data-cut-action="timeline-marker"
              data-cut-marker-class={cls}
              data-cut-marker-color={m.color ?? 'default'}
              aria-label={`Marker ${m.label} menu`}
              aria-haspopup="menu"
              aria-expanded={markerMenuId === m.id}
              onMouseDown={(e) => onMarkerDown(e, m)}
              onContextMenu={(e) => onMarkerContextMenu(e, m)}
              onClick={(e) => { if (e.detail === 0) openMenu(e.currentTarget) }}
              onKeyDown={(e) => {
                if (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10')) return
                e.preventDefault()
                // Windows Chromium also opens a menu on ContextMenu release. Keep focus here until then.
                if (e.key === 'F10') openMenu(e.currentTarget)
              }}
              onKeyUp={(e) => {
                if (e.key !== 'ContextMenu') return
                e.preventDefault()
                openMenu(e.currentTarget)
              }}
            />
          )
        })}
        {comments
          .filter((c) => c.status !== 'dismissed')
          .map((c) => ({ comment: c, time: resolveCommentTime(project, c) }))
          .map(({ comment: c, time }) => (
            <RulerPin kind="comment"
              key={c.id}
              addressed={c.status === 'addressed'}
              stale={time.status === 'stale'}
              style={{ left: msToPx(time.atMs, zoom) }}
              tooltip={`${timecode(time.atMs)} — ${c.text}${time.status === 'stale' ? ' · original clip missing' : ''}`}
              data-cut-comment-pin={c.id}
              data-cut-comment-anchor={time.status}
              aria-label={`review comment: ${c.text}`}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation()
                onSeek(time.atMs)
                onOpenComment(c.id)
              }}
            />
          ))}
        {markerGhost && (
          <RulerGuide kind="ghost"
            data-cut-marker-ghost={markerGhost.id}
            style={{ left: msToPx(markerGhost.atMs, zoom) }}
          />
        )}
      </div>
    </Hint>
  )
}
