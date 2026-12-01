import type { GreyRule } from '../types'

// Greying rules of WP21 Generate and templates. Owned by that package lane; ids start with
// 'generate.'. A condition another package also has belongs in common.ts (this package uses
// project.none, selection.no-video-clip, track.locked, track.locked-target,
// field.required-missing, operation.running and assistant.needs-setup from there).
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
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
