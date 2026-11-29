import type { GreyRule } from '../types'

// Greying rules of WP14 Inspector. Owned by that package lane; ids start with
// 'inspector.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
export const inspectorGreyRules: readonly GreyRule[] = [
  { id: 'inspector.nothing-to-reset', state: 'not-now', sentence: 'There is nothing to reset.' },
  { id: 'inspector.effect-first', state: 'not-now', sentence: 'This effect is already first.' },
  { id: 'inspector.effect-last', state: 'not-now', sentence: 'This effect is already last.' },
  { id: 'inspector.cleanup-running', state: 'busy', sentence: 'Wait for the voice cleanup to finish.' },
  // wp14b (colour, video tools, motion, camera, captions, recording zoom, shape, title)
  { id: 'inspector.ring-needs-shape', state: 'not-now', sentence: 'Choose a circle or rounded shape first.' },
  { id: 'inspector.no-grade-to-save', state: 'not-now', sentence: 'Apply a grade to this clip first.', next: { label: 'Open color controls', surface: 'color' } },
  { id: 'inspector.pick-reference', state: 'not-now', sentence: 'Choose a clip to match first.' },
  { id: 'inspector.no-reference-clip', state: 'not-now', sentence: 'Add a second video clip to match its color.' },
  { id: 'inspector.no-saved-looks', state: 'not-now', sentence: 'Save a look first, then apply it here.' },
  { id: 'inspector.stabilize-unsupported', state: 'not-now', sentence: 'These video tools do not support stabilizing.', next: { label: 'Open video setup', surface: 'settings-video-performance' } },
  { id: 'inspector.blend-base-track', state: 'not-now', sentence: 'Move the clip above another video track to blend it.' },
  { id: 'inspector.nothing-to-clear', state: 'not-now', sentence: 'This clip has no redaction to clear.' },
  { id: 'inspector.no-captions', state: 'not-now', sentence: 'Add or generate captions first.', next: { label: 'Open Transcript', surface: 'transcript' } },
  { id: 'inspector.bulk-one-match', state: 'not-now', sentence: 'There is only one match.' },
  { id: 'inspector.bulk-no-word-timing', state: 'not-now', sentence: 'These captions have no word timing to refresh from.' },
  { id: 'inspector.nothing-to-save-text', state: 'not-now', sentence: 'Edit the text to save it.' },
  { id: 'inspector.nothing-to-save-shape', state: 'not-now', sentence: 'Change a property to save it.' },
  { id: 'inspector.pick-caption-look', state: 'not-now', sentence: 'Choose a look first.' },
  { id: 'inspector.motion-source-missing', state: 'not-now', sentence: 'Relink the Motion source first.', next: { label: 'Relink source' } },
  { id: 'inspector.motion-editor-missing', state: 'not-now', sentence: 'Set up the Motion editor first.' },
  { id: 'inspector.tracking-no-footage', state: 'not-now', sentence: 'This Motion package has no footage to track.' },
  { id: 'inspector.tracking-no-layer', state: 'not-now', sentence: 'This Motion package has no layer to stabilize.' },
  { id: 'inspector.tracking-no-analysis', state: 'not-now', sentence: 'Analyze the footage first.' },
  { id: 'inspector.tracking-not-attached', state: 'not-now', sentence: 'Apply stabilization to a layer first.' },
  { id: 'inspector.zoom-updating', state: 'busy', sentence: 'Wait for the video update to finish.' },
  { id: 'inspector.detach-retimed', state: 'not-now', sentence: 'Set the speed to normal to detach audio.' },
  { id: 'inspector.crop-size-unknown', state: 'not-now', sentence: 'Cropping starts once the picture size is read.' },
  { id: 'inspector.shape-base-track', state: 'not-now', sentence: 'Move the clip above the first video track to set a shape.' },
  { id: 'inspector.ramp-too-short', state: 'not-now', sentence: 'This clip is too short for a speed ramp.' },
  { id: 'inspector.ramp-needs-plain-timing', state: 'not-now', sentence: 'Set speed to 1× and turn off reverse and freeze first.', next: { label: 'Reset speed & timing' } },
  { id: 'inspector.ramp-animation', state: 'not-now', sentence: 'Remove the pan or zoom animation to set a speed ramp.' },
  { id: 'inspector.ramp-keyframes', state: 'not-now', sentence: 'Clear the animated properties to set a speed ramp.' },
  { id: 'inspector.ramp-matte', state: 'not-now', sentence: 'Remove the background effect to set a speed ramp.' },
  { id: 'inspector.ramp-redaction', state: 'not-now', sentence: 'Remove the redaction to set a speed ramp.' },
  { id: 'inspector.ramp-stabilization', state: 'not-now', sentence: 'Turn off stabilization to set a speed ramp.' },
  { id: 'inspector.no-ramp', state: 'not-now', sentence: 'This clip has no speed ramp to clear.' },
  { id: 'inspector.curve-min-points', state: 'not-now', sentence: 'Keep at least two control points.' },
  { id: 'inspector.curve-max-points', state: 'not-now', sentence: 'Use no more than 12 control points.' },
  { id: 'inspector.duck-needs-track', state: 'not-now', sentence: 'Put speech on another audio track first.', next: { label: 'Add music or audio' } },
  { id: 'inspector.gain-automation', state: 'not-now', sentence: 'Clear the volume automation to change the gain.', next: { label: 'Clear automation' } },
  { id: 'inspector.automation-ramp', state: 'not-now', sentence: 'Clear the speed ramp to edit volume automation.' },
  { id: 'inspector.automation-too-short', state: 'not-now', sentence: 'This clip is too short for volume automation.' },
  { id: 'inspector.no-points', state: 'not-now', sentence: 'There are no automation points yet.' },
]
