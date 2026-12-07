// Timeline source-reveal actions — identity-only desktop and in-app routing.
// The facts (which source, is it offline) are returned as data; the sentences a person reads are greying rules
// (grey/timeline.ts, grey/common.ts) chosen by clipMenuFacts.ts.

import { requestSourceNavigation } from '../../app/sourceNavigation'
import { revealRegisteredSource } from '../../lib/tauri'
import { publishUserActionDone, publishUserActionMessage } from '../../lib/userActionFeedback'
import type { SourceFrameMatch } from './layout'

interface SourceRevealActionsInput {
  allowsSourceEdits: boolean
  clipAssetId: string | undefined
  isRegistered: boolean
  offline: boolean
  onClose: () => void
}

export function sourceRevealActions({
  allowsSourceEdits,
  clipAssetId,
  isRegistered,
  offline,
  onClose,
}: SourceRevealActionsInput) {
  /** The exact registered asset of this clip, or null (a title or shape, or a source no longer in the project). */
  const sourceAssetId = allowsSourceEdits && clipAssetId && isRegistered ? clipAssetId : null
  const sourceOffline = !!sourceAssetId && offline
  const revealInSurface = (destination: 'project' | 'library') => {
    if (!sourceAssetId) return
    onClose()
    requestAnimationFrame(() => requestSourceNavigation(destination, sourceAssetId))
  }
  const revealSourceFile = () => {
    if (!sourceAssetId || sourceOffline) return
    onClose()
    void revealRegisteredSource(sourceAssetId).then((reply) => (reply.status === 'launch_requested' ? publishUserActionDone(reply.message) : publishUserActionMessage(reply.message)))
  }
  return { sourceAssetId, sourceOffline, revealInSurface, revealSourceFile }
}

export function openMatchedSource(matchFrame: SourceFrameMatch | null, onClose: () => void): void {
  if (!matchFrame?.source) return
  const source = matchFrame.source
  onClose()
  requestAnimationFrame(() => {
    document.dispatchEvent(new CustomEvent('cut:open-source-monitor', {
      detail: { asset: source.asset, at_ms: source.srcMs },
    }))
  })
}
