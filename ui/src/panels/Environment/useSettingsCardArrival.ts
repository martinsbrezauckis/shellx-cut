// useSettingsCardArrival: a card row that another place sent the person to
// (openSettingsCard in lib/settingsCardTarget.ts) scrolls into view, takes focus
// and is highlighted when it arrives. No timer: the row announces itself when it
// mounts, or on the event when it was already on screen.

import { useEffect, useRef, type RefObject } from 'react'
import { SETTINGS_CARD_TARGET_EVENT, takeSettingsCardTarget } from '../../lib/settingsCardTarget'

export function useSettingsCardArrival<T extends HTMLElement>(cardId: string, title: string, role: string, selector = `[data-cut-env-card="${cardId}"]`): RefObject<T | null> {
  const rowRef = useRef<T>(null)
  useEffect(() => {
    const arrive = () => {
      if (!takeSettingsCardTarget(cardId)) return
      const el = rowRef.current
      if (!el) return
      el.scrollIntoView({ block: 'center' })
      el.focus({ preventScroll: true })
      document.dispatchEvent(new CustomEvent('cut:local-highlight', {
        detail: { selector, label: title, description: role, duration_ms: 4500, scroll: true },
      }))
    }
    // Let the drawer finish setting initial focus, including Strict Mode's mount replay.
    let mounted = true
    queueMicrotask(() => { if (mounted) arrive() })
    const onTarget = (event: Event) => {
      if ((event as CustomEvent<{ cardId?: string }>).detail?.cardId === cardId) arrive()
    }
    document.addEventListener(SETTINGS_CARD_TARGET_EVENT, onTarget)
    return () => {
      mounted = false
      document.removeEventListener(SETTINGS_CARD_TARGET_EVENT, onTarget)
    }
  }, [cardId, title, role, selector])
  return rowRef
}
