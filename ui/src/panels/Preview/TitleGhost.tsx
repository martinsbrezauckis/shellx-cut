import { useCallback, useEffect, useRef, useState, type PointerEvent, type RefObject } from 'react'
import { TitleGhostLabel } from '../../ds/inputs'
import { positionAt } from '../../ds/inputs/padModel'
import { freeTitlePreviewFontSize } from '../Title/freeStyle'

type Ghost = {
  x: number
  y: number
  text: string
  align: 'left' | 'center' | 'right'
  fontPx: number
  color: string
  background: boolean
}

const isTitleAlign = (value: unknown): value is Ghost['align'] =>
  value === 'left' || value === 'center' || value === 'right'

/** The Title drawer owns the values; this overlay only shows and drags them. */
export function TitleGhost({ stageRef, stageHeight, projectHeight }: {
  stageRef: RefObject<HTMLDivElement | null>
  stageHeight: number
  projectHeight: number
}) {
  const label = useRef<HTMLDivElement>(null)
  const [ghost, setGhost] = useState<Ghost | null>(null)
  useEffect(() => {
    const onPlace = (event: Event) => {
      const detail = event instanceof CustomEvent ? event.detail : null
      if (!detail || typeof detail !== 'object' || detail.active !== true) {
        setGhost(null)
        return
      }
      setGhost({
        x: typeof detail.x === 'number' ? detail.x : 0.5,
        y: typeof detail.y === 'number' ? detail.y : 0.85,
        text: typeof detail.text === 'string' ? detail.text : 'Title',
        align: isTitleAlign(detail.align) ? detail.align : 'center',
        fontPx: typeof detail.font_px === 'number' && Number.isFinite(detail.font_px) ? detail.font_px : 76,
        color: typeof detail.color === 'string' && /^#[a-fA-F0-9]{6}$/.test(detail.color) ? detail.color : '#FFFFFF',
        background: typeof detail.bg === 'boolean' ? detail.bg : true,
      })
    }
    document.addEventListener('cut:title-place', onPlace)
    return () => document.removeEventListener('cut:title-place', onPlace)
  }, [])
  // Measure the actual preview label, including text, padding and alignment.
  // Never move the editor's anchor just to make the handle fit.
  useEffect(() => {
    const stage = stageRef.current
    const handle = label.current
    if (!stage || !handle || !ghost) return
    const measure = () => {
      const frame = stage.getBoundingClientRect()
      const box = handle.getBoundingClientRect()
      const clipped = box.left < frame.left || box.right > frame.right ||
        box.top < frame.top || box.bottom > frame.bottom || handle.scrollWidth > handle.clientWidth
      document.dispatchEvent(new CustomEvent('cut:title-place-clipped', { detail: clipped }))
    }
    const observer = new ResizeObserver(measure)
    observer.observe(stage)
    observer.observe(handle)
    return () => observer.disconnect()
  }, [ghost, stageRef])
  useEffect(() => () => {
    document.dispatchEvent(new CustomEvent('cut:title-place-clipped', { detail: false }))
  }, [])
  const onDrag = useCallback((event: PointerEvent) => {
    const rect = stageRef.current?.getBoundingClientRect()
    if (!rect || rect.width === 0 || rect.height === 0) return
    move(positionAt(event.clientX, event.clientY, rect))
  }, [stageRef])
  if (!ghost) return null
  return (
    <TitleGhostLabel ref={label} data-cut-title-ghost="" text={ghost.text} align={ghost.align} background={ghost.background}
      x={ghost.x} y={ghost.y} fontSize={freeTitlePreviewFontSize(ghost.fontPx, projectHeight, stageHeight)}
      color={ghost.color} onDrag={onDrag} onNudge={nudge} />
  )
}

function move(detail: { x: number; y: number }) {
  document.dispatchEvent(new CustomEvent('cut:title-place-move', { detail }))
}

function nudge(detail: { x: number; y: number }) {
  document.dispatchEvent(new CustomEvent('cut:title-place-nudge', { detail }))
}
