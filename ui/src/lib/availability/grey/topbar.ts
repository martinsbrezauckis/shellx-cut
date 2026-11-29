import type { GreyRule } from '../types'

// Greying rules of WP10 Top bar and status bar. Owned by that package lane; ids start with
// 'topbar.'. A condition another package also has belongs in common.ts (project.none,
// tools.video-missing, export.odd-size and record.exit-* are there).
// A control's own running work (Render queue start, Replace timeline, Update, Stop of a job,
// the contact sheet) is shown as busy by the shared control and has no rule here.
export const topbarGreyRules: readonly GreyRule[] = [
  { id: 'topbar.render-running', state: 'busy', sentence: 'Wait for the current render to finish.' },
  { id: 'topbar.keep-hdr-format', state: 'not-now', sentence: 'Choose H.265 or AV1 to keep HDR.' },
  { id: 'topbar.keep-hdr-tools', state: 'not-now', sentence: 'Update the video tools to keep HDR.', next: { label: 'Open video tools', surface: 'settings-video-performance' } },
  { id: 'topbar.queue-checking', state: 'busy', sentence: 'Checking the export before queueing.' },
  { id: 'topbar.queue-warning', state: 'not-now', sentence: 'Review the export warning first.' },
  { id: 'topbar.queue-other-project', state: 'not-now', sentence: 'Reopen the project that owns this queue.' },
  { id: 'topbar.queue-last-delivery', state: 'not-now', sentence: 'A queue needs at least one delivery.' },
  { id: 'topbar.queue-duplicate-output', state: 'not-now', sentence: 'Choose a different file for each delivery.' },
  { id: 'topbar.queue-partial-output', state: 'not-now', sentence: 'Choose files for all deliveries or use the defaults.' },
  { id: 'topbar.queue-split-folders', state: 'not-now', sentence: 'Choose all delivery files in one folder.' },
  { id: 'topbar.otio-importing', state: 'busy', sentence: 'Wait for the timeline import to finish.' },
  { id: 'topbar.sequence-busy', state: 'busy', sentence: 'Wait for the sequence change to finish.' },
  { id: 'topbar.sequence-delete-active', state: 'not-now', sentence: 'Switch sequences before deleting this one.' },
  { id: 'topbar.sequence-name-empty', state: 'not-now', sentence: 'Enter a sequence name first.' },
]
