import type { GreyRule } from '../types'

// Greying rules of WP12 Timeline. Owned by that package lane; ids start with
// 'timeline.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
//
// Three lanes (wp12a, wp12b, wp12c) write into this one file: each lane keeps
// its rules under its own heading so the merge is a plain append. Ids and
// sentences are unique across the lanes.
export const timelineGreyRules: readonly GreyRule[] = [
  // wp12a: toolbar, track headers, voiceover
  { id: 'timeline.zoom-out-limit', state: 'not-now', sentence: 'The whole timeline is already in view.' },
  { id: 'timeline.zoom-in-limit', state: 'not-now', sentence: 'The timeline is already fully zoomed in.' },
  { id: 'timeline.no-video', state: 'not-now', sentence: 'Import a video first.', next: { label: 'Import media', verb: 'media.import' } },
  { id: 'timeline.voiceover-locked', state: 'not-now', sentence: 'Unlock this audio track to record voiceover.', next: { label: 'Unlock track', verb: 'edit.track_lock' } },
  { id: 'timeline.voiceover-mic-missing', state: 'not-now', sentence: 'Choose an available microphone first.' },
  { id: 'timeline.voiceover-mic-blocked', state: 'not-now', sentence: 'Fix the microphone problem first.' },
  { id: 'timeline.voiceover-checking', state: 'busy', sentence: 'Wait for the microphone check to finish.' },
  { id: 'timeline.voiceover-active', state: 'busy', sentence: 'Stop or cancel the current voiceover first.' },
  { id: 'timeline.voiceover-finishing', state: 'busy', sentence: 'Wait for the voiceover to finish.' },
  // wp12c: context menus, popovers, dialogs of the timeline.
  { id: 'timeline.click-outside-clip', state: 'not-now', sentence: 'Right-click inside the clip to choose the point.' },
  { id: 'timeline.clipboard-empty', state: 'not-now', sentence: 'Copy or cut a clip first.' },
  { id: 'timeline.copy-needs-video-track', state: 'not-now', sentence: 'A video clip needs a video track.' },
  { id: 'timeline.copy-needs-audio-track', state: 'not-now', sentence: 'An audio clip needs an audio track.' },
  { id: 'timeline.fit-speed-range', state: 'not-now', sentence: 'This clip needs a speed outside 0.25× to 4× to fit.' },
  { id: 'timeline.range-in-late', state: 'not-now', sentence: 'Click earlier to leave room for the range.' },
  { id: 'timeline.range-out-early', state: 'not-now', sentence: 'Click later to leave room for the range.' },
  { id: 'timeline.match-playhead-off', state: 'not-now', sentence: 'Move the playhead onto the video clip first.' },
  { id: 'timeline.source-unregistered', state: 'not-now', sentence: 'This clip’s source is no longer in the project.' },
  { id: 'timeline.match-speed-ramp', state: 'not-now', sentence: 'Clear the speed ramp to match a frame.' },
  { id: 'timeline.match-none', state: 'not-now', sentence: 'Match Frame has no source frame here.' },
  { id: 'timeline.no-other-source', state: 'not-now', sentence: 'Import another compatible clip first.', next: { label: 'Import media', verb: 'media.import' } },
  { id: 'timeline.nest-needs-run', state: 'not-now', sentence: 'Select clips that sit next to each other on one track.' },
  { id: 'timeline.transition-needs-neighbour', state: 'not-now', sentence: 'Put another clip right next to this one first.' },
  { id: 'timeline.crossfade-none', state: 'not-now', sentence: 'This cut has no crossfade to clear.' },
  { id: 'timeline.paste-attributes-none', state: 'not-now', sentence: 'Choose at least one attribute to paste.' },
  { id: 'timeline.sync-needs-two', state: 'not-now', sentence: 'Select two or more clips to sync.' },
  { id: 'timeline.multicam-needs-tracks', state: 'not-now', sentence: 'Put each camera angle on its own video track.' },
  { id: 'timeline.cut-to-beat-needs-beats', state: 'not-now', sentence: 'Add a music bed with beats first.', next: { label: 'Open Music bed', surface: 'music' } },
  { id: 'timeline.detach-audio-first', state: 'not-now', sentence: 'Detach the audio first.' },
  { id: 'timeline.linked-doubled', state: 'not-now', sentence: 'Detach the duplicate linked clip first.' },
]
