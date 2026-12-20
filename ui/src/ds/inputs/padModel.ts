// The pure part of the Position pad: the nine anchors, a pointer's place in the frame,
// and what the arrow keys do. Positions are fractions of the frame, 0..1 from the top
// left. No React, no DOM (ds-inputs-pad-model.test.ts).

export interface PadAnchor { id: string; label: string; x: number; y: number }

/** The nine anchors in reading order. The labels are the DEFAULT names (the site may pass its own). */
export const DEFAULT_ANCHORS: readonly PadAnchor[] = [
  { id: 'top-left', label: 'Top left', x: 0.1, y: 0.1 },
  { id: 'top-center', label: 'Top center', x: 0.5, y: 0.1 },
  { id: 'top-right', label: 'Top right', x: 0.9, y: 0.1 },
  { id: 'middle-left', label: 'Middle left', x: 0.1, y: 0.5 },
  { id: 'center', label: 'Center', x: 0.5, y: 0.5 },
  { id: 'middle-right', label: 'Middle right', x: 0.9, y: 0.5 },
  { id: 'bottom-left', label: 'Bottom left', x: 0.1, y: 0.9 },
  { id: 'bottom-center', label: 'Bottom center', x: 0.5, y: 0.9 },
  { id: 'bottom-right', label: 'Bottom right', x: 0.9, y: 0.9 },
]

const clamp01 = (n: number) => Math.min(1, Math.max(0, n))

/** The position under a pointer at (clientX, clientY) in a frame of `rect`, rounded to 1/1000. */
export function positionAt(clientX: number, clientY: number, rect: { left: number; top: number; width: number; height: number }): { x: number; y: number } {
  if (rect.width <= 0 || rect.height <= 0) return { x: 0, y: 0 }
  return {
    x: Math.round(clamp01((clientX - rect.left) / rect.width) * 1000) / 1000,
    y: Math.round(clamp01((clientY - rect.top) / rect.height) * 1000) / 1000,
  }
}

/** An arrow's movement (1 %, Shift 10 %), independent of the last rendered position. */
export function positionDeltaForKey(key: string, shift = false): { x: number; y: number } | null {
  const step = shift ? 0.1 : 0.01
  const moves: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }
  const move = moves[key]
  return move ? { x: move[0], y: move[1] } : null
}

/** The position after an arrow key, or null for another key. */
export function positionAfterKey(key: string, x: number, y: number, shift = false): { x: number; y: number } | null {
  const delta = positionDeltaForKey(key, shift)
  if (!delta) return null
  return { x: Math.round(clamp01(x + delta.x) * 1000) / 1000, y: Math.round(clamp01(y + delta.y) * 1000) / 1000 }
}
