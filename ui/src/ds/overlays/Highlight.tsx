// Highlight: the guide overlay. It points at a REAL control (the manual and the agent reveal a feature without
// performing it): a ring and a halo around the element, and a chip with its label and a short description. It never
// blocks the control and never performs its action: the whole overlay lets the pointer through, only the chip's close
// button takes a click. The caller's logic stays where it is (HighlightOverlay.tsx: which element a spec names, the
// scroll into view, the duration, Escape); this file draws what that logic resolved.
//
//   <Highlight target={element} label="Split" description="Cuts the clip at the playhead." onClose={clear} />
//   <Highlight target={null} label="Split" notFound={<>target not found: [data-cut-split]</>} onClose={clear} />
//
// The ring FOLLOWS the target (a frame loop while mounted: a timeline that scrolls, a drawer that slides); nothing is
// drawn until the target is fully inside the window, so no chip points at an off-screen, clipped ring. Beside the
// window's edge the ring hugs in a few pixels instead of being painted off-window. The chip is announced in a polite
// live region (the label and the description), and the control keeps its own name. The pulse stops under reduced motion.
import { useEffect, useRef, useState, type ButtonHTMLAttributes, type HTMLAttributes, type ReactNode, type Ref } from 'react'
import { cx, Layer, layerClassName, scopeOf } from '../base'
import { CloseButton } from './CloseButton'
import { placeMeasuredChip } from './highlightPlacement'
export { placeMeasuredChip } from './highlightPlacement'

/** The default name of the chip's close button (`closeLabel` replaces it). */
export const DEFAULT_HIGHLIGHT_CLOSE_LABEL = 'Close highlight'
const RING_CLASS = 'ds-hl__ring'
/** Use this selector when confirming the shared ring has reached its target. */
export const HIGHLIGHT_RING_SELECTOR = `.${RING_CLASS}`

interface Box { top: number; left: number; width: number; height: number }

/** Viewport rectangles are already zoomed; fixed CSS offsets are not. */
function layerScale(): number {
  let scale = 1
  for (let node: Element | null = document.querySelector('[data-ds-layer-root]') ?? document.body; node; node = node.parentElement) {
    const zoom = Number.parseFloat(getComputedStyle(node).zoom)
    if (Number.isFinite(zoom) && zoom > 0) scale *= zoom
  }
  return scale
}

/** The ring sits GROW px outside the control; MARGIN keeps its line and halo on the window. Sizes of the geometry,
 * not of the look (the look is in overlays.css). */
export const RING_GROW = 3
export const RING_MARGIN = 5
const CHIP_GAP = 8
const CHIP_HEIGHT = 80
const CHIP_WIDTH = 320
const WINDOW_EDGE = 8

export function insideWindow(rect: { left: number; top: number; right: number; bottom: number; width: number; height: number }, width: number, height: number): boolean {
  return rect.width > 0 && rect.height > 0 && rect.left >= 0 && rect.top >= 0 && rect.right <= width && rect.bottom <= height
}

/** The ring's box: the target grown by RING_GROW, every side kept RING_MARGIN inside the window. */
export function ringBox(box: Box, width: number, height: number): Box {
  const top = Math.max(RING_MARGIN, box.top - RING_GROW)
  const left = Math.max(RING_MARGIN, box.left - RING_GROW)
  const right = Math.min(width - RING_MARGIN, box.left + box.width + RING_GROW)
  const bottom = Math.min(height - RING_MARGIN, box.top + box.height + RING_GROW)
  return { top, left, width: Math.max(0, right - left), height: Math.max(0, bottom - top) }
}

/** The chip under the target when there is room, else above it; kept inside the window sideways. */
export function chipPlace(box: Box, width: number, height: number, obstacles: readonly Box[] = []): { top: number; left: number } {
  const below = box.top + box.height + CHIP_GAP
  const above = box.top - CHIP_GAP
  const top = below + CHIP_HEIGHT < height ? below : Math.max(WINDOW_EDGE, above - CHIP_HEIGHT + CHIP_GAP)
  const left = Math.max(WINDOW_EDGE, Math.min(box.left, width - CHIP_WIDTH))
  if (obstacles.length === 0) return { top, left }
  const candidates = [{ top, left },
    ...obstacles.flatMap((obstacle) => [
      { top: Math.max(WINDOW_EDGE, box.top), left: obstacle.left - CHIP_WIDTH - CHIP_GAP },
      { top: Math.max(WINDOW_EDGE, box.top), left: obstacle.left + obstacle.width + CHIP_GAP },
      { top: obstacle.top + obstacle.height + CHIP_GAP, left },
      { top: obstacle.top - CHIP_HEIGHT - CHIP_GAP, left },
    ])]
  const overlaps = (a: Box, b: Box) => a.left < b.left + b.width && a.left + a.width > b.left && a.top < b.top + b.height && a.top + a.height > b.top
  return candidates.find((point) => {
    const chip = { ...point, width: CHIP_WIDTH, height: CHIP_HEIGHT }
    return point.left >= WINDOW_EDGE && point.top >= WINDOW_EDGE && point.left + CHIP_WIDTH <= width && point.top + CHIP_HEIGHT <= height && !overlaps(chip, box) && !obstacles.some((obstacle) => overlaps(chip, obstacle))
  }) ?? { top, left }
}

export interface HighlightProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title'> {
  ref?: Ref<HTMLDivElement>
  /** The real element. Null with `notFound`: the chip alone, centred, saying it was not found. */
  target: Element | null
  label?: ReactNode
  description?: ReactNode
  /** Draw the chip even without label and description (a highlight that stays until cleared). */
  alwaysChip?: boolean
  /** The message of a target that was not found (the caller's words). */
  notFound?: ReactNode
  onClose?: () => void
  closeLabel?: string
  /** Props of the close button (`data-cut-highlight-close` today). Part name: close. */
  closeProps?: ButtonHTMLAttributes<HTMLButtonElement> & { [attribute: `data-${string}`]: string | undefined }
}

export function Highlight({ target, label, description, alwaysChip, notFound, onClose, closeLabel = DEFAULT_HIGHLIGHT_CLOSE_LABEL, closeProps, className, ref, ...rest }: HighlightProps) {
  const [box, setBox] = useState<Box | null>(null)
  const [measurement, setMeasurement] = useState<{ target: Element; top: number; left: number } | null>(null)
  const chipRef = useRef<HTMLDivElement>(null)
  const [announce, setAnnounce] = useState('')
  const [size, setSize] = useState(() => ({ width: window.innerWidth, height: window.innerHeight }))
  const [coordinateScale, setCoordinateScale] = useState(1)

  // Follow the target.
  useEffect(() => {
    if (!target) { setBox(null); return }
    let frame = 0
    const measure = () => {
      const rect = target.getBoundingClientRect()
      const width = window.innerWidth
      const height = window.innerHeight
      setCoordinateScale(layerScale())
      setSize((previous) => (previous.width === width && previous.height === height ? previous : { width, height }))
      const next: Box | null = insideWindow(rect, width, height) ? { top: rect.top, left: rect.left, width: rect.width, height: rect.height } : null
      setBox((previous) => (previous === next || (previous && next && previous.top === next.top && previous.left === next.left && previous.width === next.width && previous.height === next.height) ? previous : next))
      const chip = chipRef.current
      const chipBox = chip?.getBoundingClientRect()
      if (next && chipBox && chipBox.width && chipBox.height) {
        const boxes = (selector: string) => Array.from(document.querySelectorAll(selector)).filter((el) => {
          const style = getComputedStyle(el)
          const r = el.getBoundingClientRect()
          return r.width > 0 && r.height > 0 && style.display !== 'none' && style.visibility !== 'hidden'
        }).map((el) => { const r = el.getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height } })
        const surfaces = boxes('.ds-pop, .ds-drawer, .ds-dialog, [role=menu], [role=dialog], [role=listbox]')
        const topbar = boxes('[data-cut-panel="topbar"]')[0] ?? null
        const point = placeMeasuredChip(ringBox(next, width, height), width, height, { width: chipBox.width, height: chipBox.height }, surfaces, topbar)
        setMeasurement((previous) => previous && previous.target === target && previous.left === point.left && previous.top === point.top ? previous : { target, ...point })
      }
      frame = requestAnimationFrame(measure)
    }
    measure()
    return () => cancelAnimationFrame(frame)
  }, [target])

  // The live region exists first, its text arrives after (so it is announced).
  const text = [typeof label === 'string' ? label : '', typeof description === 'string' ? description : '', typeof notFound === 'string' ? notFound : ''].filter(Boolean).join('. ')
  useEffect(() => {
    const timer = setTimeout(() => setAnnounce(text), 50)
    return () => clearTimeout(timer)
  }, [text])

  const missing = target === null
  const scope = scopeOf(target)
  const ring = box ? ringBox(box, size.width, size.height) : null
  const place = box && measurement?.target === target ? measurement : null
  return (
    <Layer>
      <HighlightView
        {...rest}
        ref={ref}
        theme={scope.theme}
        media={scope.media}
        className={className}
        announce={announce}
        missing={missing}
        ring={ring}
        coordinateScale={coordinateScale}
        chipAt={place}
        chipRef={chipRef}
        measuring={Boolean(box && !place)}
        label={label}
        description={description}
        notFound={notFound}
        showChip={missing || (Boolean(label || description || alwaysChip) && box !== null)}
        onClose={onClose}
        closeLabel={closeLabel}
        closeProps={closeProps}
      />
    </Layer>
  )
}

export interface HighlightViewProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title'> {
  ref?: Ref<HTMLDivElement>
  theme?: string
  media?: boolean
  announce?: string
  missing: boolean
  ring: Box | null
  /** Cumulative CSS zoom of the portal, for viewport-to-fixed coordinates. */
  coordinateScale?: number
  chipAt: { top: number; left: number } | null
  chipRef?: Ref<HTMLDivElement>
  measuring?: boolean
  label?: ReactNode
  description?: ReactNode
  notFound?: ReactNode
  showChip: boolean
  onClose?: () => void
  closeLabel: string
  closeProps?: HighlightProps['closeProps']
  /** In flow inside a box (the component sheet): the ring and the chip are placed by their own coordinates in it. */
  inline?: boolean
}

/** What Highlight draws, given the boxes: the ring, the chip, the live region. The component sheet draws it in a box. */
export function HighlightView({ theme, media, announce, missing, ring, coordinateScale = 1, chipAt, chipRef, measuring, label, description, notFound, showChip, onClose, closeLabel, closeProps, inline, className, ref, ...rest }: HighlightViewProps) {
  const ringStyle = ring ? { ...ring, left: ring.left / coordinateScale, top: ring.top / coordinateScale, width: ring.width / coordinateScale, height: ring.height / coordinateScale } : undefined
  return (
    <div
      {...rest}
      ref={ref}
      data-theme={theme}
      className={cx(!inline && layerClassName('popover'), 'ds-hl', inline && 'ds-hl--inline', missing && 'ds-hl--missing', media && 'ds-on-media', className)}
    >
      <div role="status" className="ds-sr-only">{announce}</div>
      {!missing && ring ? <div className={RING_CLASS} style={ringStyle} aria-hidden="true" /> : null}
      {showChip ? (
        <div ref={chipRef} className="ds-hl__chip" data-ds-hl-chip="" style={missing ? undefined : chipAt ? { top: chipAt.top / coordinateScale, left: chipAt.left / coordinateScale } : measuring ? { top: 8, left: 8, visibility: 'hidden' } : undefined}>
          <div className="ds-hl__copy">
            <div className="ds-hl__label">{label}</div>
            {missing ? (notFound ? <div className="ds-hl__description">{notFound}</div> : null) : description ? <div className="ds-hl__description">{description}</div> : null}
          </div>
          {onClose ? <CloseButton {...closeProps} size="xs" className="ds-hl__close" label={closeLabel} onClick={(event) => { closeProps?.onClick?.(event); onClose() }} /> : null}
        </div>
      ) : null}
    </div>
  )
}
