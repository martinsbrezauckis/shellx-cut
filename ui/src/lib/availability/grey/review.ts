import type { GreyRule } from '../types'

// Greying rules of WP17 Review. Owned by that package lane; ids start with
// 'review.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
export const reviewGreyRules: readonly GreyRule[] = [
  { id: 'review.not-latest-edit', state: 'not-now', sentence: 'Undo the later edits first, or use the Undo that keeps them.' },
  { id: 'review.no-output-file', state: 'not-now', sentence: 'Render again to make the video file.' },
  { id: 'review.rerun-needs-profile', state: 'not-now', sentence: 'Render again before re-running output checks.' },
  { id: 'review.no-brand-kit', state: 'not-now', sentence: 'Save a brand kit first.', next: { label: 'Edit brand kit' } },
  { id: 'review.brand-saving', state: 'busy', sentence: 'Wait for the brand kit to finish saving.' },
  { id: 'review.no-captions', state: 'not-now', sentence: 'There are no captions on the timeline yet.', next: { label: 'Open Transcript', surface: 'transcript' } },
  { id: 'review.nothing-to-compare', state: 'not-now', sentence: 'Make an edit or save a comparison point first.', next: { label: 'Open Agent Chat', surface: 'chat' } },
  { id: 'review.last-scope-kind', state: 'not-now', sentence: 'Keep at least one scope selected.' },
]
