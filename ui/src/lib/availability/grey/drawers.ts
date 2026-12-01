import type { GreyRule } from '../types'

// Greying rules of WP15 Drawers and small tool panels. Owned by that package lane; ids start with
// 'drawers.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
export const drawersGreyRules: readonly GreyRule[] = [
  { id: 'drawers.import-running', state: 'busy', sentence: 'Wait for the media import to finish.' },
  { id: 'drawers.stock-added', state: 'not-now', sentence: 'This media has already been added.' },
  { id: 'drawers.stock-needs-setup', state: 'not-now', sentence: 'Set up this media source first.' },
  { id: 'drawers.folder-missing', state: 'not-now', sentence: 'Choose a folder to search first.' },
  { id: 'drawers.search-term-missing', state: 'not-now', sentence: 'Type a search term first.' },
  { id: 'drawers.search-not-prepared', state: 'not-now', sentence: 'Prepare search first.', next: { label: 'Prepare search' } },
  { id: 'drawers.search-preparing', state: 'busy', sentence: 'Wait for search preparation to finish.' },
  { id: 'drawers.not-in-sequence', state: 'not-now', sentence: 'Add this source to the current sequence first.' },
  { id: 'drawers.no-rows-to-copy', state: 'not-now', sentence: 'There are no rows to copy.' },
  { id: 'drawers.review-transfer', state: 'busy', sentence: 'Wait for the review transfer to finish.' },
  { id: 'drawers.comment-empty', state: 'not-now', sentence: 'Write a review note first.' },
  { id: 'drawers.last-format', state: 'not-now', sentence: 'Keep at least one output format.' },
  { id: 'drawers.script-empty', state: 'not-now', sentence: 'Paste a script first.' },
  { id: 'drawers.broll-describe', state: 'not-now', sentence: 'Describe the b-roll to find first.' },
  { id: 'drawers.plan-added', state: 'not-now', sentence: 'This plan has already been added.' },
  { id: 'drawers.plan-format', state: 'not-now', sentence: 'Change the project format, then plan again.' },
  { id: 'drawers.no-restore-point', state: 'not-now', sentence: 'This run has no saved restore point.' },
  { id: 'drawers.preview-first', state: 'not-now', sentence: 'Preview the plan first.', next: { label: 'Preview plan' } },
  { id: 'drawers.no-music', state: 'not-now', sentence: 'Import an audio file to use as music.', next: { label: 'Import audio' } },
  // ---- wp15b: the tool panels (Color, Kinetic captions, Layer, Remove background, Shape, Title) ----
  { id: 'drawers.kinetic-no-captions', state: 'not-now', sentence: 'Generate captions first.', next: { label: 'Open Transcript', surface: 'transcript' } },
  { id: 'drawers.kinetic-running', state: 'busy', sentence: 'Wait for the captions to finish animating.' },
  { id: 'drawers.layer-size-unread', state: 'busy', sentence: 'Wait for the picture size to be read.' },
  { id: 'drawers.layer-no-pan-zoom', state: 'not-now', sentence: 'Apply a pan or zoom first.' },
  { id: 'drawers.layer-no-keyframes', state: 'not-now', sentence: 'Add a keyframe point first.' },
  { id: 'drawers.matte-checking', state: 'busy', sentence: 'Checking whether background removal is installed.' },
  { id: 'drawers.matte-check-failed', state: 'not-now', sentence: 'Background removal could not be checked.', next: { label: 'Check again' } },
  { id: 'drawers.matte-not-installed', state: 'not-now', sentence: 'Install background removal to cut out a subject.', next: { label: 'Install background removal' } },
  { id: 'drawers.matte-installing', state: 'busy', sentence: 'Wait for the installation to finish.' },
  { id: 'drawers.matte-premium-unsupported', state: 'not-now', sentence: 'Premium needs an NVIDIA graphics card.' },
  { id: 'drawers.shape-out-before-in', state: 'not-now', sentence: 'Set Out after In to give the shape a duration.' },
  { id: 'drawers.title-out-before-in', state: 'not-now', sentence: 'Set Out after In to give the title a duration.' },
  { id: 'drawers.title-no-text', state: 'not-now', sentence: 'Enter the title text first.' },
  { id: 'drawers.timeline-empty', state: 'not-now', sentence: 'Add a clip to the timeline first.' },
]
