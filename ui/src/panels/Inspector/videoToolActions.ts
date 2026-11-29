import type { VerbResult } from '../../lib/client'

export function openVideoSetup() {
  document.dispatchEvent(new CustomEvent('cut:open-ui-surface', { detail: { id: 'settings-video-performance' } }))
}

export function applyVisual(promise: Promise<VerbResult | null>): void {
  void promise.then((result) => {
    if (result?.ok) document.dispatchEvent(new CustomEvent('cut:show-composed'))
  })
}
