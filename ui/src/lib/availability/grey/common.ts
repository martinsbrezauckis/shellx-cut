import type { GreyRule } from '../types'

// Greying rules shared by more than one package. One condition, one sentence:
// reuse these ids instead of writing the same condition again in a package file.
// Each rule is written on one line with plain string literals: the project's
// availability check reads them as text.
export const commonGreyRules: readonly GreyRule[] = [
  { id: 'project.none', state: 'not-now', sentence: 'Open or create a project first.', next: { label: 'Open Projects', surface: 'projects', verb: 'project.open' } },
  { id: 'project.no-media', state: 'not-now', sentence: 'Import media to begin.', next: { label: 'Import media', verb: 'media.import' } },
  { id: 'selection.no-clip', state: 'not-now', sentence: 'Select a clip on the timeline first.', next: { verb: 'ui.select' } },
  { id: 'track.locked', state: 'not-now', sentence: 'Unlock the track to change this clip.', next: { label: 'Unlock track', verb: 'edit.track_lock' } },
  { id: 'history.nothing-to-undo', state: 'not-now', sentence: 'There is nothing to undo.' },
  { id: 'history.nothing-to-redo', state: 'not-now', sentence: 'There is nothing to redo.' },
  { id: 'selection.no-video-clip', state: 'not-now', sentence: 'Select a video clip first.' },
  { id: 'track.locked-target', state: 'not-now', sentence: 'Unlock this track to put media on it.', next: { label: 'Unlock track', verb: 'edit.track_lock' } },
  { id: 'clip.speed-ramp', state: 'not-now', sentence: 'Clear the speed ramp first.', next: { label: 'Clear speed ramp' } },
  { id: 'track.at-front', state: 'not-now', sentence: 'The track is already at the front.' },
  { id: 'track.at-back', state: 'not-now', sentence: 'The track is already at the back.' },
  { id: 'transcript.none', state: 'not-now', sentence: 'Transcribe a clip first.', next: { label: 'Open Transcript', surface: 'transcript' } },
  { id: 'source.offline', state: 'not-now', sentence: 'Relink this source first.', next: { label: 'Relink source' } },
  { id: 'source.changed', state: 'not-now', sentence: 'This source changed; relink it or use the new file.', next: { label: 'Open Assets', surface: 'assets' } },
  { id: 'field.required-missing', state: 'not-now', sentence: 'Fill in the required fields first.', next: { label: 'Show empty field' } },
  { id: 'operation.running', state: 'busy', sentence: 'Wait for the current operation to finish.' },
  { id: 'render.none-yet', state: 'not-now', sentence: 'Render a video first.' },
  { id: 'captions.not-installed', state: 'not-now', sentence: 'Install captions first.', next: { label: 'Install captions' } },
  { id: 'tools.video-missing', state: 'not-now', sentence: 'Install video tools first.', next: { label: 'Install video tools' } },
  { id: 'tools.video-checking', state: 'busy', sentence: 'Wait for the video tools check to finish.' },
  { id: 'tools.video-unverified', state: 'not-now', sentence: 'Check the video tools in Settings first.', next: { label: 'Open video setup' } },
  { id: 'assistant.needs-setup', state: 'not-now', sentence: 'Set up this assistant in Settings first.', next: { label: 'Open Services & integrations', surface: 'settings-services-integrations' } },
  { id: 'export.odd-size', state: 'not-now', sentence: 'Make the picture size even to export.', next: { label: 'Make the size even' } },
  { id: 'record.exit-countdown', state: 'not-now', sentence: 'Cancel the countdown before returning to Edit.', next: { label: 'Cancel countdown' } },
  { id: 'record.exit-starting', state: 'busy', sentence: 'Wait for the recording to start.' },
  { id: 'record.exit-recording', state: 'not-now', sentence: 'Stop the recording before returning to Edit.', next: { label: 'Stop recording', verb: 'screen_record.stop' } },
  { id: 'record.exit-finalizing', state: 'busy', sentence: 'Wait for the recording to finish saving.' },
  { id: 'record.exit-recovery', state: 'not-now', sentence: 'Check this recording before returning to Edit.', next: { label: 'Open the recording check' } },
]
