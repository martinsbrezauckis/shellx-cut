import { useCallback, useEffect, useRef, useState } from 'react'
import { LAYOUT_DEFAULTS, LAYOUT_BOUNDS, useLayout } from '../layout/useLayout'
import { clamp } from './model'
import { CENTER_FLOOR, CENTER_FLOOR_COMPACT, COMPACT_MAX_WIDTH, LEFT_FLOOR, LEFT_FLOOR_COMPACT, shellColumns, type RailMode } from './shellColumns'

/** pixel minimums for the transcript|preview split. */
const MIN_TRANSCRIPT_PX = 320
const MIN_PREVIEW_PX = 480
const MIN_TIMELINE_PX = 160
/** The timeline never takes more than this share of the column (the drag clamp). */
const MAX_TIMELINE_SHARE = 0.6
const [MIN_RAIL_PX, MAX_RAIL_PX] = LAYOUT_BOUNDS.railW

/** The keyboard range of one splitter: its size in px, the limits, what a key stores, what a double click resets to. */
export interface SplitterKeys {
  value: number
  min: number
  max: number
  onResize: (next: number) => void
  onReset: () => void
}
export interface AppLayoutKeys { split: SplitterKeys; timeline: SplitterKeys; rail: SplitterKeys }

export function useAppLayoutController(projectSession: number) {
  const [layout, setLayout] = useLayout()

  const middleRef = useRef<HTMLDivElement>(null)
  const mainRef = useRef<HTMLDivElement>(null)
  const splitRef = useRef<HTMLDivElement>(null)

  // What the divider drag may not cross: the floors of the window's size and the room kept clear for a floating rail.
  const splitLimits = useRef({ reserve: 0, leftFloor: MIN_TRANSCRIPT_PX, centerFloor: MIN_PREVIEW_PX })
  const dragSplit = useCallback(
    (clientX: number) => {
      const r = splitRef.current?.getBoundingClientRect()
      if (!r || r.width <= 0) return
      const { reserve, leftFloor, centerFloor } = splitLimits.current
      const hi = Math.max(leftFloor, r.width - reserve - centerFloor - 1)
      const px = clamp(clientX - r.left, leftFloor, hi)
      setLayout((l) => ({ ...l, txFrac: px / r.width }))
    },
    [setLayout],
  )

  const [splitW, setSplitW] = useState(0)
  useEffect(() => {
    const el = splitRef.current
    if (!el) return
    let frame = 0
    const commitWidth = (width: number) => {
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(() => {
        setSplitW((current) => Math.abs(current - width) < 0.5 ? current : width)
      })
    }
    const ro = new ResizeObserver((entries) => commitWidth(entries[0].contentRect.width))
    ro.observe(el)
    commitWidth(el.getBoundingClientRect().width)
    return () => {
      cancelAnimationFrame(frame)
      ro.disconnect()
    }
  }, [projectSession])

  // The column the timeline sits in: its height bounds the timeline splitter's keyboard range.
  const [mainH, setMainH] = useState(0)
  useEffect(() => {
    const el = mainRef.current
    if (!el) return
    const ro = new ResizeObserver((entries) => setMainH((current) => Math.abs(current - entries[0].contentRect.height) < 0.5 ? current : entries[0].contentRect.height))
    ro.observe(el)
    setMainH(el.getBoundingClientRect().height)
    return () => ro.disconnect()
  }, [projectSession])

  // The keyed project provider remounts the row, so reattach its observer on a project change.
  // The row all three columns share, and whether the window uses the compact floors: the one input of shellColumns.
  const [middleW, setMiddleW] = useState(0)
  const [compact, setCompact] = useState(() => typeof window !== 'undefined' && window.innerWidth <= COMPACT_MAX_WIDTH)
  useEffect(() => {
    const el = middleRef.current
    const onResize = () => setCompact(window.innerWidth <= COMPACT_MAX_WIDTH)
    window.addEventListener('resize', onResize)
    if (!el) return () => window.removeEventListener('resize', onResize)
    const ro = new ResizeObserver((entries) => setMiddleW((current) => Math.abs(current - entries[0].contentRect.width) < 0.5 ? current : entries[0].contentRect.width))
    ro.observe(el)
    setMiddleW(el.getBoundingClientRect().width)
    return () => { window.removeEventListener('resize', onResize); ro.disconnect() }
  }, [projectSession])
  const railMode: RailMode = layout.workspaceMode !== 'edit' || layout.railCollapsed ? 'none' : layout.railPinned ? 'pinned' : 'overlay'
  const columns = shellColumns({ middleW, txFrac: layout.txFrac, railW: layout.railW, rail: railMode, leftCollapsed: layout.leftCollapsed, compact })
  splitLimits.current = {
    reserve: columns.reserve,
    leftFloor: compact ? LEFT_FLOOR_COMPACT : LEFT_FLOOR,
    centerFloor: compact ? CENTER_FLOOR_COMPACT : CENTER_FLOOR,
  }
  const txWidth = middleW > 0 ? `${columns.left}px` : `${layout.txFrac * 100}%`

  const dragTimeline = useCallback(
    (_x: number, clientY: number) => {
      const r = mainRef.current?.getBoundingClientRect()
      if (!r || r.height <= 0) return
      const h = clamp(r.bottom - clientY, MIN_TIMELINE_PX, r.height * 0.6)
      setLayout((l) => ({ ...l, tlH: Math.round(h) }))
    },
    [setLayout],
  )

  const dragRail = useCallback(
    (clientX: number) => {
      const r = middleRef.current?.getBoundingClientRect()
      if (!r) return
      const w = clamp(r.right - clientX, MIN_RAIL_PX, MAX_RAIL_PX)
      setLayout((l) => ({ ...l, railW: Math.round(w) }))
    },
    [setLayout],
  )

  // Keyboard and double-click for the three splitters: sizes in px, the same clamps as the drag.
  const splitPx = middleW > 0 ? columns.left : 0
  const splitMax = Math.max(splitLimits.current.leftFloor, splitW - columns.reserve - splitLimits.current.centerFloor - 1)
  const resizeSplit = useCallback((px: number) => {
    if (splitW > 0) setLayout((l) => ({ ...l, txFrac: px / splitW }))
  }, [setLayout, splitW])
  const resetSplit = useCallback(() => setLayout((l) => ({ ...l, txFrac: LAYOUT_DEFAULTS.txFrac })), [setLayout])
  const resizeTimeline = useCallback((h: number) => setLayout((l) => ({ ...l, tlH: Math.round(h) })), [setLayout])
  const resetTimeline = useCallback(() => setLayout((l) => ({ ...l, tlH: LAYOUT_DEFAULTS.tlH })), [setLayout])
  const resizeRail = useCallback((w: number) => setLayout((l) => ({ ...l, railW: Math.round(w) })), [setLayout])
  const resetRail = useCallback(() => setLayout((l) => ({ ...l, railW: LAYOUT_DEFAULTS.railW })), [setLayout])
  const keyboardSplitters: AppLayoutKeys = {
    split: { value: Math.round(splitPx), min: splitLimits.current.leftFloor, max: Math.round(splitMax), onResize: resizeSplit, onReset: resetSplit },
    timeline: { value: layout.tlH, min: MIN_TIMELINE_PX, max: Math.max(MIN_TIMELINE_PX, Math.floor(mainH * MAX_TIMELINE_SHARE)), onResize: resizeTimeline, onReset: resetTimeline },
    rail: { value: layout.railW, min: MIN_RAIL_PX, max: MAX_RAIL_PX, onResize: resizeRail, onReset: resetRail },
  }

  return {
    keyboardSplitters,
    layout,
    setLayout,
    middleRef,
    mainRef,
    splitRef,
    txWidth,
    /** The rail's width after the give-way (px) and the room the center keeps clear for a floating rail. */
    railPx: columns.rail || layout.railW,
    railReserve: columns.reserve,
    dragSplit,
    dragTimeline,
    dragRail,
  }
}
