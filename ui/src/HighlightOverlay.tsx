// HighlightOverlay — the agent-driven element highlight (ui.highlight verb).
// Role: when an agent calls ui.highlight{selector|clip|panel, label, description},
// the server relays a ui_command to this client; App stores the spec and mounts
// this overlay, which RESOLVES the target element, draws an animated outline over
// its bounding box, and shows a label/description chip beside it — so it is
// visible on screen WHICH control the agent is driving and WHY (guided demos +
// debugging; the shellX / ShellX Canvas debug-highlight, brought to Cut).
//
// The overlay FOLLOWS the target (re-measures on scroll/resize + a rAF tick while
// active) so it stays glued even as the timeline scrolls or a drawer animates.
// Auto-clears after duration_ms (0 = stay until cleared/replaced). Pure view, no
// verbs, no state mutation; clicks pass through except for the dismiss button.
//
// Callers: App.tsx (mounts when a highlight spec is active). The ring and the chip are the
// shared Highlight; this file keeps what only the app knows: which element a spec names, the
// scroll, the timer, and the Escape that dismisses it.

import { useEffect, useRef, useState } from 'react'
import { highlightTargetName } from './app/uiHighlightTargets'
import { UI_COMMAND_CONFIRM_TIMEOUT_MS } from './app/uiCommandCommit'
import { Highlight } from './ds/overlays'

export interface HighlightSpec {
  /** Resolve the target by exactly one of these. */
  selector?: string
  clip?: string
  panel?: string
  label?: string
  description?: string
  /** Auto-clear after N ms (0 = stay until cleared/replaced). Default 3500. */
  duration_ms?: number
  /** Scroll the target into view first (default true). */
  scroll?: boolean
  /** Monotonic nonce so re-highlighting the SAME target re-triggers the effect. */
  n: number
  /** A Manual reveal is dismissed when the person starts another action. */
  dismissOnInteraction?: boolean
}

/** Build the CSS selector for a spec (selector wins, then clip, then panel). */
function specSelector(s: HighlightSpec): string | null {
  if (s.selector) return s.selector
  if (s.clip) return `[data-cut-clip="${CSS.escape(s.clip)}"]`
  if (s.panel) return `[data-cut-panel="${CSS.escape(s.panel)}"]`
  return null
}

export default function HighlightOverlay({ spec, onClear }: { spec: HighlightSpec | null; onClear: () => void }) {
  // The element the spec names, or null when it is not on the page (the shared Highlight then says so).
  const [target, setTarget] = useState<HTMLElement | null>(null)
  const [resolved, setResolved] = useState(false)
  const clearRef = useRef(onClear)
  clearRef.current = onClear

  useEffect(() => {
    if (!spec) return
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClear()
    }
    // Capture before Timeline's bubble-phase Escape shortcut clears selection and
    // re-renders. Do not prevent or stop the event: the normal editor Escape
    // behavior must still run after the highlight has dismissed.
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [spec, onClear])

  useEffect(() => {
    if (!spec?.dismissOnInteraction) return
    const dismiss = () => clearRef.current()
    const onKey = (e: KeyboardEvent) => { if (!['Shift', 'Control', 'Alt', 'Meta'].includes(e.key)) dismiss() }
    window.addEventListener('pointerdown', dismiss, true)
    window.addEventListener('keydown', onKey, true)
    return () => { window.removeEventListener('pointerdown', dismiss, true); window.removeEventListener('keydown', onKey, true) }
  }, [spec])

  useEffect(() => {
    if (!spec) { setTarget(null); setResolved(false); return }
    const sel = specSelector(spec)
    const el = sel ? document.querySelector<HTMLElement>(sel) : null
    setTarget(el)
    setResolved(true)
    if (!el) {
      // Honest: a target that is not found shows a centred "not found" chip briefly
      // rather than silently doing nothing (the agent gets visible feedback).
      const t = setTimeout(() => clearRef.current(), 1800)
      return () => clearTimeout(t)
    }
    if (spec.scroll !== false) el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' })
  }, [spec])

  useEffect(() => {
    if (!spec || !target) return
    let frame = 0
    let seen = false
    let hiddenFrames = 0
    let clearTimer: ReturnType<typeof setTimeout> | null = null
    const started = performance.now()
    // A long timeline scroll can take more than the ordinary 1.2s reveal
    // window under load. Keep the target alive until the command's own
    // alignment deadline; that waiter still refuses any ring it cannot see.
    const revealTimeout = spec.scroll === false ? 1200 : UI_COMMAND_CONFIRM_TIMEOUT_MS + 250
    const check = () => {
      const rect = target.getBoundingClientRect()
      const style = getComputedStyle(target)
      const inside = target.isConnected && rect.width > 0 && rect.height > 0 && rect.left >= 0 && rect.top >= 0 && rect.right <= innerWidth && rect.bottom <= innerHeight && style.visibility !== 'hidden' && style.display !== 'none'
      const visible = inside && [[0.2, 0.2], [0.8, 0.2], [0.5, 0.5], [0.2, 0.8], [0.8, 0.8]].every(([x, y]) => {
        const hit = document.elementsFromPoint(rect.left + rect.width * x, rect.top + rect.height * y).find((el) => !el.closest('.ds-hl'))
        return Boolean(hit && (target.contains(hit) || hit.contains(target)))
      })
      if (visible) {
        if (!seen) {
          // Duration measures time the person can actually see the ring and
          // chip, not time spent bringing a distant timeline clip into view.
          const duration = spec.duration_ms ?? 3500
          if (duration > 0) clearTimer = setTimeout(() => clearRef.current(), duration)
        }
        seen = true
        hiddenFrames = 0
      }
      else if (!target.isConnected || style.visibility === 'hidden' || style.display === 'none' || (seen && ++hiddenFrames >= 2) || (!seen && performance.now() - started > revealTimeout)) { clearRef.current(); return }
      frame = requestAnimationFrame(check)
    }
    frame = requestAnimationFrame(check)
    return () => { cancelAnimationFrame(frame); if (clearTimer) clearTimeout(clearTimer) }
  }, [spec, target])

  if (!spec || !resolved) return null
  return (
    <Highlight
      data-cut-highlight={target ? (spec.selector ?? spec.clip ?? spec.panel ?? '') : undefined}
      data-cut-highlight-missing={target ? undefined : ''}
      target={target}
      label={spec.label ?? highlightTargetName(target) ?? 'Highlight'}
      description={spec.description}
      alwaysChip={spec.duration_ms === 0}
      notFound={target ? undefined : 'The highlighted control was not found.'}
      onClose={onClear}
      closeLabel="Close highlight"
      closeProps={{ 'data-cut-highlight-close': '' }}
    />
  )
}
