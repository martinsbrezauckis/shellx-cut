import { useLayoutEffect, useRef } from 'react'

export interface TimelineGestureHudState {
  x: number
  y: number
  label: string
  sub?: string
  tone: 'info' | 'warn'
  /** Asset cards already show a filename below the pointer. */
  above?: boolean
}

interface TimelineGestureHudProps {
  hud: TimelineGestureHudState | null
}

const EDGE = 8

/** The readout that follows the cursor. After it is drawn it is moved back inside the
 * window (left of the cursor at the right edge, above it at the bottom edge); its width
 * is capped in CSS so a sentence wraps instead of leaving the window. */
export default function TimelineGestureHud({ hud }: TimelineGestureHudProps) {
  const ref = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = ref.current
    if (!el || !hud) return
    const box = el.getBoundingClientRect()
    let left = hud.x + 14
    let top = hud.y + 16
    if (left + box.width > window.innerWidth - EDGE) left = Math.max(EDGE, hud.x - 14 - box.width)
    if (hud.above || top + box.height > window.innerHeight - EDGE) top = Math.max(EDGE, hud.y - 16 - box.height)
    el.style.left = `${left}px`
    el.style.top = `${top}px`
  }, [hud])
  if (!hud) return null

  return (
    <div
      ref={ref}
      className={`tl-hud tl-hud--${hud.tone}`}
      data-cut-hud
      data-cut-hud-tone={hud.tone}
      style={{ left: hud.x + 14, top: hud.y + 16 }}
    >
      <span className="tl-hud__label">{hud.label}</span>
      {hud.sub && <span className="tl-hud__sub">{hud.sub}</span>}
    </div>
  )
}
