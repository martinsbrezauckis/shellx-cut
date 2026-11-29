import { planTranscription } from './transcribeAgain'

/** Decide whether a direct transcription may start, asking the person in the shared
 * Dialog (an async answer) instead of the browser's blocking confirm. A first transcript
 * overwrites nothing and never asks; replacing one asks every time. Returns the asset to
 * transcribe, or null when nothing should start. */
export async function planTranscriptionAsync(
  asset: string | null,
  hasTranscript: boolean,
  confirmReplace: () => Promise<boolean>,
): Promise<string | null> {
  if (!asset) return null
  // planTranscription keeps the one rule (no asset: nothing; a replacement needs its yes);
  // the answer is awaited first so the synchronous rule can be reused unchanged.
  const answer = hasTranscript ? await confirmReplace() : true
  return planTranscription(asset, hasTranscript, () => answer)
}
