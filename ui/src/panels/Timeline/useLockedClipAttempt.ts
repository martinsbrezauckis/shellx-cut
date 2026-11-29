// A press on a clip whose track is locked. Selecting stays silent and works; a DRAG
// (or a razor click) is an attempt to change a locked clip, so it is refused in words:
// live on the cursor readout while the pointer is down, and as a notice at release.
// One window listener pair exists only between the press and the release: no state
// and no hook per clip, so the clip layer's render cost is unchanged.

import { useCallback, type Dispatch, type MouseEvent as ReactMouseEvent, type SetStateAction } from 'react'
import { publishUserActionMessage } from '../../lib/userActionFeedback'
import { DRAG_THRESHOLD_PX } from './layout'
import type { TimelineGestureHudState } from './TimelineGestureHud'
import { ruleSentence, unlockTrackStep } from './timelineSentences'

/** Say a refusal in the app's one notice channel (the same words as the readout). */
export function refuseInWords(sentence: string, unlockTrackId?: string): void {
  publishUserActionMessage(sentence, { source: 'app', ...(unlockTrackId ? { step: unlockTrackStep(unlockTrackId) } : {}) })
}

export function useLockedClipAttempt(setHud: Dispatch<SetStateAction<TimelineGestureHudState | null>>) {
  /** A drag from a locked clip: readout while it lasts, notice when it ends. */
  const watchDrag = useCallback((press: ReactMouseEvent, trackId: string) => {
    const sentence = ruleSentence('track.locked')
    const startX = press.clientX
    const startY = press.clientY
    let moved = false
    const onMove = (e: MouseEvent) => {
      if (!moved && Math.hypot(e.clientX - startX, e.clientY - startY) < DRAG_THRESHOLD_PX) return
      moved = true
      setHud({ x: e.clientX, y: e.clientY, label: 'Locked', sub: sentence, tone: 'warn' })
    }
    const onUp = () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
      setHud(null)
      if (moved) refuseInWords(sentence, trackId)
    }
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
  }, [setHud])
  /** A razor click or any other single press that would edit: refuse at once. */
  const refuseNow = useCallback((trackId: string) => refuseInWords(ruleSentence('track.locked'), trackId), [])
  return { watchDrag, refuseNow }
}
