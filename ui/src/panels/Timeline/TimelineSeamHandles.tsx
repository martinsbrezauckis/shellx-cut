import type { MouseEvent } from 'react'
import { msToPx, shortDur, timecode, type Seam } from './layout'
import { Hint } from '../../components/Hint'

interface TimelineSeamHandlesProps {
  trackName: string
  locked: boolean
  seams: Seam[]
  activeSeam: Seam | null
  zoom: number
  onSeamDown: (e: MouseEvent<HTMLButtonElement>, seam: Seam) => void
}

export default function TimelineSeamHandles({
  trackName,
  locked,
  seams,
  activeSeam,
  zoom,
  onSeamDown,
}: TimelineSeamHandlesProps) {
  return (
    <>
      {seams.map((seam) => {
        const active = activeSeam?.leftId === seam.leftId && activeSeam?.rightId === seam.rightId
        const action = seam.xfadeMs > 0 ? `Edit crossfade (${shortDur(seam.xfadeMs)})` : 'Add a crossfade'
        const label = `${action} on ${trackName} at ${timecode(seam.laidMs)}`
        return (
          <Hint as="button"
            type="button"
            key={`seam:${seam.leftId}:${seam.rightId}`}
            className={`tl-seam ds-focusable${seam.xfadeMs > 0 ? ' tl-seam--xfade' : ''}${active ? ' tl-seam--active' : ''}`}
            // laidMs = the visible boundary in render space; atMs is EDITORIAL
            // (dispatch-only) and diverges from the drawn position after an
            // upstream crossfade — never position by it.
            style={{ left: msToPx(seam.laidMs, zoom) }}
            data-cut-action="seam"
            data-cut-seam={`${seam.leftId}:${seam.rightId}`}
            data-cut-seam-xfade={seam.xfadeMs || undefined}
            aria-label={label}
            aria-haspopup="dialog"
            aria-expanded={active}
            aria-disabled={locked || undefined}
            describe={locked}
            tip={locked ? `Unlock track ${trackName} first` : label}
            onKeyDown={(e) => {
              // Keep native button activation, but keep Space out of the playback shortcuts.
              if (e.key === ' ' || e.key === 'Enter') e.stopPropagation()
            }}
            onMouseDown={(e) => onSeamDown(e, seam)}
            onClick={(e) => {
              // Pointer presses already toggled on mouse down. Keyboard and assistive clicks have no press count.
              if (e.detail === 0) onSeamDown(e, seam)
            }}
          />
        )
      })}
    </>
  )
}
