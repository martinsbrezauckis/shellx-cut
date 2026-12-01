import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { InspectorSectionOpenStore } from '../../components/inspector/InspectorSection'

/** Keeps Inspector section open/collapsed states across per-clip TrackLockGate remounts
 *  and preserves scroll position when switching clips within the same project session. */
export function useInspectorViewState(projectSession: number, scopeId: string) {
  const [openMap, setOpenMap] = useState<Record<string, boolean>>({})
  const openMapRef = useRef(openMap)
  openMapRef.current = openMap

  const sectionOpenStore = useMemo<InspectorSectionOpenStore>(() => ({
    getOpen: (sectionKey, defaultOpen) => {
      const stored = openMapRef.current[`${projectSession}\0${sectionKey}`]
      return stored === undefined ? defaultOpen : stored
    },
    setOpen: (sectionKey, open) => {
      const k = `${projectSession}\0${sectionKey}`
      setOpenMap((prev) => (prev[k] === open ? prev : { ...prev, [k]: open }))
    },
  }), [projectSession])

  const bodyRef = useRef<HTMLDivElement | null>(null)
  const scopeScrollRef = useRef<Record<string, number>>({})
  const lastMediaScrollRef = useRef<{ projectSession: number; top: number } | null>(null)
  const prevRef = useRef<{ projectSession: number; scopeId: string }>({ projectSession, scopeId })
  const pendingRef = useRef<{ target: number; expected: number } | null>(null)

  const onBodyScroll = useCallback(() => {
    const el = bodyRef.current
    if (!el) return
    if (pendingRef.current && Math.abs(el.scrollTop - pendingRef.current.expected) > 1) {
      pendingRef.current = null
    }
    scopeScrollRef.current[`${projectSession}\0${scopeId}`] = el.scrollTop
    if (scopeId.startsWith('media:')) {
      lastMediaScrollRef.current = { projectSession, top: el.scrollTop }
    }
  }, [projectSession, scopeId])

  useLayoutEffect(() => {
    const el = bodyRef.current
    const prev = prevRef.current
    prevRef.current = { projectSession, scopeId }
    pendingRef.current = null
    if (!el) return
    if (prev.projectSession !== projectSession) {
      lastMediaScrollRef.current = null
      el.scrollTop = 0
      return
    }
    if (prev.scopeId === scopeId) return
    const saved = scopeScrollRef.current[`${projectSession}\0${scopeId}`]
    const lastMedia = lastMediaScrollRef.current?.projectSession === projectSession
      ? lastMediaScrollRef.current.top
      : undefined
    const target = scopeId.startsWith('media:')
      ? (saved ?? lastMedia ?? el.scrollTop)
      : (saved ?? 0)
    el.scrollTop = target
    if (target <= el.scrollTop + 1) return
    // Child effects may expand async after initial mount; keep restoring until target or user scroll.
    pendingRef.current = { target, expected: el.scrollTop }
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(() => {
      const pending = pendingRef.current
      if (!pending) { ro.disconnect(); return }
      el.scrollTop = pending.target
      pending.expected = el.scrollTop
      if (el.scrollTop >= pending.target - 1) {
        pendingRef.current = null
        ro.disconnect()
      }
    })
    for (const child of Array.from(el.children)) ro.observe(child)
    return () => { ro.disconnect() }
  }, [projectSession, scopeId])

  return { sectionOpenStore, bodyRef, onBodyScroll }
}
