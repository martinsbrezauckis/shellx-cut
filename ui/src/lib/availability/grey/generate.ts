import type { GreyRule } from '../types'

// Rules for Generate and templates use the `generate.` prefix.
// Rules shared with other screens live in common.ts.
export const generateGreyRules: readonly GreyRule[] = [
  { id: 'generate.busy-media', state: 'busy', sentence: 'Wait for media generation to finish.' },
  { id: 'generate.media-describe', state: 'not-now', sentence: 'Describe what to generate first.' },
  { id: 'generate.prompt-describe', state: 'not-now', sentence: 'Describe the design first.' },
  { id: 'generate.brief-write', state: 'not-now', sentence: 'Write the brief first.' },
  { id: 'generate.reference-limit', state: 'not-now', sentence: 'Remove a reference before adding another.' },
  { id: 'generate.insert-needs-track', state: 'not-now', sentence: 'Add or unlock a video track first.' },
  { id: 'generate.take-busy', state: 'busy', sentence: 'Wait for the take to be placed.' },
  { id: 'generate.take-none', state: 'not-now', sentence: 'Select a take first.' },
  { id: 'generate.compare-needs-two', state: 'not-now', sentence: 'Select two takes from the same request.' },
  { id: 'generate.compare-limit', state: 'not-now', sentence: 'Only two takes from one request can be compared.' },
  { id: 'generate.take-unverified', state: 'not-now', sentence: 'Use another take: this file failed its check.' },
]
