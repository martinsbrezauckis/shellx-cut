import type { GreyRule } from '../types'

// Greying rules of WP13 Preview, mixer, mask. Owned by that package lane; ids start with
// 'preview.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
export const previewGreyRules: readonly GreyRule[] = [
  { id: 'preview.mask-needs-base-clip', state: 'not-now', sentence: 'Select a clip on the base video track first.' },
  { id: 'preview.no-region', state: 'not-now', sentence: 'Draw a region on the preview first.' },
  { id: 'preview.mask-busy', state: 'busy', sentence: 'Wait for the mask change to finish.' },
  { id: 'preview.no-section', state: 'not-now', sentence: 'Select clips or drag a range on the ruler first.' },
  { id: 'preview.no-edit-to-compare', state: 'not-now', sentence: 'Make an edit first to compare it with the earlier frame.' },
  { id: 'preview.track-no-source', state: 'not-now', sentence: 'Put a clip with sound on this track first.' },
  { id: 'preview.measure-running', state: 'busy', sentence: 'Wait for the other loudness measurement to finish.' },
  { id: 'preview.no-audio-tracks', state: 'not-now', sentence: 'Add an audio track to begin mixing.', next: { label: 'Add audio track', verb: 'edit.add_track' } },
]
