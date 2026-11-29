import type { VerbResult } from '../../lib/client'
import { userVerbFailureMessage } from '../../lib/userActionFeedback'

// The words a person reads when a call of this panel fails: the engine's
// message made plain (no verb names, no codes) or the section's own fallback
// sentence ("The title could not be updated. Try again."). Never the raw code.
export function failureText(result: VerbResult, fallback: string): string {
  return userVerbFailureMessage(result, fallback) ?? fallback
}

// A clip is named by its file name (never its id): "talking_head.mp4", and the
// track when two clips share a name: "talking_head.mp4 (v2)".
export function clipLabels(
  clips: ReadonlyArray<{ id: string; trackId: string; assetName: string }>,
): Map<string, string> {
  const count = new Map<string, number>()
  for (const clip of clips) count.set(clip.assetName, (count.get(clip.assetName) ?? 0) + 1)
  return new Map(clips.map((clip) => [
    clip.id,
    (count.get(clip.assetName) ?? 0) > 1 ? `${clip.assetName} (${clip.trackId})` : clip.assetName,
  ]))
}
