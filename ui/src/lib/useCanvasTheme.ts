import { useSyncExternalStore } from 'react'

// Canvas pixels do not follow CSS changes. Share one observer across all mounted waveforms.
const themeListeners = new Set<() => void>()
let themeVersion = 0
let themeObserver: MutationObserver | null = null
function subscribeTheme(listener: () => void): () => void {
  themeListeners.add(listener)
  if (!themeObserver && typeof MutationObserver !== 'undefined') {
    themeObserver = new MutationObserver(() => { themeVersion += 1; themeListeners.forEach((l) => l()) })
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] })
  }
  return () => {
    themeListeners.delete(listener)
    if (themeListeners.size === 0) { themeObserver?.disconnect(); themeObserver = null }
  }
}
const themeSnapshot = () => themeVersion

export function useCanvasTheme(): number {
  return useSyncExternalStore(subscribeTheme, themeSnapshot, themeSnapshot)
}
