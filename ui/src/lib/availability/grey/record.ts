import type { GreyRule } from '../types'

// Greying rules of WP16 Record. Owned by that package lane; ids start with
// 'record.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
export const recordGreyRules: readonly GreyRule[] = [
  // wp16a begin
  { id: 'record.source-none', state: 'not-now', sentence: 'Choose a screen or window to record.' },
  { id: 'record.checks-running', state: 'busy', sentence: 'Wait for the source checks to finish.' },
  { id: 'record.capture-not-ready', state: 'not-now', sentence: 'Fix the capture check first.', next: { label: 'Check again' } },
  { id: 'record.screen-permission', state: 'not-now', sentence: 'Allow screen recording in System Settings first.' },
  { id: 'record.start-unconfirmed', state: 'not-now', sentence: 'Restart the app before recording again.' },
  { id: 'record.frame-rate-draft', state: 'not-now', sentence: 'Apply a valid frame rate first.' },
  { id: 'record.keys-need-access', state: 'not-now', sentence: 'Turn off Show keystrokes or allow input access.' },
  { id: 'record.keys-no-access', state: 'not-now', sentence: 'Allow pointer and keyboard access to show keystrokes.' },
  { id: 'record.keys-pause', state: 'not-now', sentence: 'Stop the paused recording to change Show keystrokes.' },
  { id: 'record.keys-raw', state: 'not-now', sentence: 'Choose Polished clip in Edit to show keystrokes.', next: { label: 'Choose Polished clip in Edit' } },
  { id: 'record.window-pause', state: 'not-now', sentence: 'Turn off Pause and resume to record a window.', next: { label: 'Turn off Pause and resume' } },
  { id: 'record.camera-unusable', state: 'not-now', sentence: 'Choose a working camera or turn the camera off.' },
  { id: 'record.pause-needs-display', state: 'not-now', sentence: 'Choose one of the listed displays for Pause and resume.' },
  { id: 'record.export-running', state: 'busy', sentence: 'Wait for the export to finish.' },
  { id: 'record.export-other-project', state: 'not-now', sentence: 'Return to the previous project to check its export first.' },
  { id: 'record.recovery-running', state: 'busy', sentence: 'Wait for the recovery to finish.' },
  { id: 'record.sound-test-running', state: 'busy', sentence: 'Wait for the sound test to finish.' },
  { id: 'record.pause-checking', state: 'busy', sentence: 'Cut is checking the recording.' },
  { id: 'record.pause-unknown', state: 'not-now', sentence: 'The recording state is unknown.' },
  { id: 'record.locked-recording', state: 'not-now', sentence: 'Stop the recording to change these settings.', next: { label: 'Stop recording', verb: 'screen_record.stop' } },
  { id: 'record.pause-on', state: 'not-now', sentence: 'Turn off Pause and resume to use this.', next: { label: 'Turn off Pause and resume' } },
  { id: 'record.raw-mode', state: 'not-now', sentence: 'Switch to Polished clip in Edit to use this.', next: { label: 'Use polished clip' } },
  // wp16a end
  // wp16b begin
  // Camera, timer, pause and region wording of the settings controls.
  { id: 'record.camera-none', state: 'not-now', sentence: 'Connect a camera, then refresh the sources.', next: { label: 'Refresh sources' } },
  { id: 'record.camera-presentation-fixed', state: 'not-now', sentence: 'The screen ended, so the camera stays in its chosen mode.' },
  { id: 'record.timer-fixed', state: 'not-now', sentence: 'The video timer is fixed for this recording.' },
  { id: 'record.timer-off-live', state: 'not-now', sentence: 'The video timer was off when this recording started.' },
  { id: 'record.timer-ended', state: 'not-now', sentence: 'Reset or restart the ended timer.' },
  { id: 'record.pause-unsupported', state: 'not-now', sentence: 'This setup does not support pause and resume.' },
  { id: 'record.region-no-selection', state: 'not-now', sentence: 'Choose and review an area before recording.', next: { label: 'Choose area' } },
  { id: 'record.region-unapplied', state: 'not-now', sentence: 'Apply the position and size before using this area.' },
  { id: 'record.region-desktop', state: 'not-now', sentence: 'Choose the area in the desktop app.' },
  { id: 'record.region-unsupported', state: 'not-now', sentence: 'Choose Display or use the desktop app to select an area.' },
  { id: 'record.region-rehearsal', state: 'not-now', sentence: 'Use the area preview, or record a short take with Start.' },
  { id: 'record.region-preview-pending', state: 'not-now', sentence: 'Wait for the area preview or check screen recording permission.' },
  // wp16b end
]
