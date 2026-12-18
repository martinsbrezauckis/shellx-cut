// panels/Preview/TransformHandles — on-canvas DIRECT-MANIPULATION handles for an
// overlay clip's transform (edit.transform). Click the overlay to show a bounding
// box with corner handles; drag the body to move,
// drag a CORNER to scale (uniform — the engine has one `scale`, so corner-scale is
// always proportional; we deliberately do NOT ship an aspect-lock toggle that would
// do nothing). This uses PointerEvents so normalized state remains the single
// source of truth and two-way-syncs with the Layer sliders.
//
// Coordinate mapping is direct here: the `.pv-stage` is the normalized space —
// overlays already position at left=x·100% / top=y·100% / size=scale·100% of the
// stage (overlayBoxStyle). So a pixel drag → normalized delta = Δpx / stageRect.dim.
// transform is TOP-LEFT-origin fractions (ox = W·x; NO factor of 2).
//
// Live feedback: onLive fires every move (Preview moves the actual overlay <video>
// with the box); onCommit fires once on pointer-up (edit.transform) — matching the
// timeline doctrine of NO optimistic commit mid-drag.
//
// Callers: Preview/index.tsx (one per selected, currently-visible overlay).
// Deps: lib/client (ClipTransform).

import { useLayoutEffect, useRef, useState, type PointerEvent as RPointerEvent, type RefObject } from 'react'
import { TransformGrips, type TransformMode as Mode } from '../../ds/inputs/TransformGrips'
import { greyAnswer } from '../../lib/availability/greyRules'
import type { ClipTransform } from '../../lib/client'

type T = (ClipTransform & { opacity: number })

const MIN_SCALE = 0.05

/** Clamp a transform: scale into [MIN_SCALE, 1], and x/y so the box stays fully
 *  inside the frame (x,y ∈ [0, 1−scale]). Keeps the overlay on-canvas + visible. */
function clampT(t: T, aspect: number): T {
  const shaped = t.shape && t.shape !== 'rect'
  const scale = Math.min(shaped ? Math.min(1, 1 / aspect) : 1, Math.max(MIN_SCALE, t.scale))
  const max = Math.max(0, 1 - scale)
  return {
    ...t,
    x: Math.min(max, Math.max(0, t.x)),
    y: Math.min(Math.max(0, 1 - scale * aspect), Math.max(0, t.y)),
    scale,
    opacity: t.opacity,
  }
}

interface DragState {
  mode: Mode
  startX: number
  startY: number
  start: T
  last: T
}

export function TransformHandles({
  clipId,
  transform,
  stageRef,
  onLive,
  onCommit,
  pinResizePosition = false,
  sourceAspect,
  locked = false,
  onCancel,
}: {
  clipId: string
  transform: T
  sourceAspect?: number
  locked?: boolean
  stageRef: RefObject<HTMLDivElement | null>
  onLive: (t: T) => void
  onCommit: (t: T, resize: boolean) => void
  /** Keyed cameras resize about their visible top-left, like Inspector Size. */
  pinResizePosition?: boolean
  onCancel?: () => void
}) {
  const drag = useRef<DragState | null>(null)
  const [dragging, setDragging] = useState<Mode>()
  const cancelDrag = useRef<(() => void) | null>(null)
  const keyEdit = useRef<{ next: T; resize: boolean } | null>(null)
  useLayoutEffect(() => () => {
    cancelDrag.current?.()
    if (keyEdit.current) {
      keyEdit.current = null
      onCancel?.()
    }
  }, [locked, clipId])

  const aspectOf = (s: T, rect: DOMRect) => s.shape && s.shape !== 'rect' ? rect.width / rect.height
    : sourceAspect ? rect.width / rect.height / sourceAspect : 1

  // Keep the opposite corner fixed unless the camera is pinned to its recorded position.
  const resize = (s: T, mode: Mode, size: number, aspect: number) => {
    const scale = Math.min(1, Math.max(MIN_SCALE, size))
    const x = !pinResizePosition && mode.endsWith('l') ? s.x + s.scale - scale : s.x
    const y = !pinResizePosition && mode.startsWith('t') ? s.y + s.scale * aspect - scale * aspect : s.y
    return clampT({ ...s, x, y, scale }, aspect)
  }

  // Match PositionPad's 1% / Shift 10% steps. Auto-repeat previews live and
  // produces just one edit when the key is released or focus leaves the grip.
  const step = (mode: Mode, key: string, shift: boolean) => {
    const rect = stageRef.current?.getBoundingClientRect()
    if (drag.current || !rect || !rect.width || !rect.height) return
    const s = keyEdit.current?.next ?? transform
    const aspect = aspectOf(s, rect)
    const delta = shift ? 0.1 : 0.01
    const dx = key === 'ArrowLeft' ? -delta : key === 'ArrowRight' ? delta : 0
    const dy = key === 'ArrowUp' ? -delta : key === 'ArrowDown' ? delta : 0
    const next = mode === 'move'
      ? clampT({ ...s, x: s.x + dx, y: s.y + dy }, aspect)
      : resize(s, mode, s.scale + (dx || -dy), aspect)
    if (next.x === s.x && next.y === s.y && next.scale === s.scale) return
    keyEdit.current = { next, resize: mode !== 'move' }
    onLive(next)
  }
  const endStep = () => {
    const edit = keyEdit.current
    keyEdit.current = null
    if (edit) onCommit(edit.next, edit.resize)
  }

  const begin = (mode: Mode, e: RPointerEvent) => {
    if (drag.current || keyEdit.current) return
    setDragging(mode)
    const { pointerId } = e
    const start = transform
    drag.current = { mode, startX: e.clientX, startY: e.clientY, start, last: start }
    // Pointer capture keeps the drag alive if the cursor leaves the grip; guard
    // it (a synthetic/edge pointer can make setPointerCapture throw).
    try {
      e.currentTarget.setPointerCapture?.(pointerId)
    } catch {
      /* no active pointer to capture — window listeners below still track it */
    }

    const onMove = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return
      const d = drag.current
      const rect = stageRef.current?.getBoundingClientRect()
      if (!d || !rect || rect.width <= 0 || rect.height <= 0) return
      const s = d.start
      const aspect = aspectOf(s, rect)
      let next: T
      if (d.mode === 'move') {
        const dxN = (ev.clientX - d.startX) / rect.width
        const dyN = (ev.clientY - d.startY) / rect.height
        next = clampT({ ...s, x: s.x + dxN, y: s.y + dyN }, aspect)
      } else {
        // Normally hold the OPPOSITE corner fixed. Keyed cameras keep their
        // recorded top-left instead, so resizing is the same operation as Size.
        // The size calculation's anchor is the corner
        // diagonally across from the dragged one; scale = the larger of the
        // cursor→anchor spans (uniform), then recompute top-left to pin the anchor.
        const anchorX = d.mode === 'tl' || d.mode === 'bl' ? s.x + s.scale : s.x
        const anchorY = d.mode === 'tl' || d.mode === 'tr' ? s.y + s.scale * aspect : s.y
        const cx = (ev.clientX - rect.left) / rect.width
        const cy = (ev.clientY - rect.top) / rect.height
        const size = Math.max(Math.abs(cx - anchorX), Math.abs(cy - anchorY) / aspect)
        next = resize(s, d.mode, size, aspect)
      }
      d.last = next
      onLive(next)
    }
    const finish = (ev?: PointerEvent) => {
      if (ev && ev.pointerId !== pointerId) return
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', finish)
      window.removeEventListener('pointercancel', finish)
      const d = drag.current
      drag.current = null
      cancelDrag.current = null
      setDragging(undefined)
      if (ev?.type !== 'pointerup') { onCancel?.(); return }
      // Clicking a keyed bubble must not turn into a hand placement.
      if (d && (d.last.x !== d.start.x || d.last.y !== d.start.y || d.last.scale !== d.start.scale)) {
        onCommit(d.last, d.mode !== 'move')
      } else onCancel?.()
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', finish)
    window.addEventListener('pointercancel', finish)
    cancelDrag.current = finish
  }

  // The box geometry IS the normalized transform as % of the stage.
  const box = {
    left: `${(transform.x * 100).toFixed(3)}%`,
    top: `${(transform.y * 100).toFixed(3)}%`,
    width: `${(transform.scale * 100).toFixed(3)}%`,
    ...(transform.shape && transform.shape !== 'rect'
      ? { height: 'auto', aspectRatio: '1' }
      : sourceAspect ? { height: 'auto', aspectRatio: String(sourceAspect) }
        : { height: `${(transform.scale * 100).toFixed(3)}%` }),
  }

  return (
    <TransformGrips data-cut-xform clipId={clipId} className="pv-xform" style={box} transform={transform}
      availability={greyAnswer({ 'track.locked': locked })} dragging={dragging}
      onStart={begin} onStep={step} onEndStep={endStep} />
  )
}
