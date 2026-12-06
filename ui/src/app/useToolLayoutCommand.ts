import { useEffect, type Dispatch, type SetStateAction } from 'react'
import type { LayoutState } from '../layout/useLayout'

/** ui.view {tools_pinned, tools_collapsed, review_collapsed} relayed by the UI
 * command controller. Each sets only its own preference. */
export function useToolLayoutCommand(setLayout: Dispatch<SetStateAction<LayoutState>>): void {
  useEffect(() => {
    const onLayout = (e: Event) => {
      if (!(e instanceof CustomEvent)) return
      const { pinned, collapsed, reviewCollapsed } = e.detail ?? {}
      if ([pinned, collapsed, reviewCollapsed].every((value) => value === undefined)) return
      setLayout((layout) => ({
        ...layout,
        ...(typeof pinned === 'boolean' ? { railPinned: pinned } : {}),
        ...(typeof collapsed === 'boolean' ? { railCollapsed: collapsed } : {}),
        ...(typeof reviewCollapsed === 'boolean' ? { reviewCollapsed } : {}),
      }))
    }
    document.addEventListener('cut:set-tool-layout', onLayout)
    return () => document.removeEventListener('cut:set-tool-layout', onLayout)
  }, [setLayout])
}
