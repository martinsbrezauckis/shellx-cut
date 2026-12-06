import { useEffect, type MutableRefObject } from 'react'

/** ui.view {timeline_zoom} relayed by the UI command controller: the same zoom
 * as the toolbar buttons, keeping the playhead where it is on screen. */
export function useTimelineZoomCommand(
  applyZoom: (nextZoom: number, anchorMs: number) => void,
  current: MutableRefObject<{ playheadMs: number }>,
): void {
  useEffect(() => {
    const onZoom = (e: Event) => {
      if (e instanceof CustomEvent && typeof e.detail?.zoom === 'number') {
        applyZoom(e.detail.zoom, current.current.playheadMs)
      }
    }
    document.addEventListener('cut:set-timeline-zoom', onZoom)
    return () => document.removeEventListener('cut:set-timeline-zoom', onZoom)
  }, [applyZoom, current])
}
