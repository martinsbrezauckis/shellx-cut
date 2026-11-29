import type { GreyRule } from '../types'

// Greying rules of WP20 Transcript and the agent chat. Owned by that package lane; ids start with
// 'transcript.' (the file's name), chat rules included. A condition another package also has
// lives in common.ts (operation.running, captions.not-installed, assistant.needs-setup,
// project.none, project.no-media, selection.no-clip).
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
export const transcriptGreyRules: readonly GreyRule[] = [
  { id: 'transcript.pause-amount', state: 'not-now', sentence: 'Choose how much pause to remove first.' },
  { id: 'transcript.speech-setup', state: 'not-now', sentence: 'Set up this speech service in Settings first.', next: { label: 'Open Services & integrations', surface: 'settings-services-integrations' } },
  { id: 'transcript.speech-pick-source', state: 'not-now', sentence: 'Select a transcribed clip or words first.' },
  { id: 'transcript.reel-other-source', state: 'not-now', sentence: 'Clear the reel to use a different source.', next: { label: 'Clear reel' } },
  { id: 'transcript.source-checking', state: 'busy', sentence: 'Wait for the source check to finish.' },
  { id: 'transcript.source-unknown', state: 'not-now', sentence: 'Check that the source file is available.' },
  { id: 'transcript.chat-busy', state: 'busy', sentence: 'Wait for the current edit to finish.' },
  { id: 'transcript.chat-no-assets', state: 'not-now', sentence: 'Import media before attaching it.', next: { label: 'Import media' } },
  { id: 'transcript.chat-unreadable', state: 'not-now', sentence: 'Start a new conversation to continue.', next: { label: 'Start new conversation' } },
  { id: 'transcript.chat-attach-limit', state: 'not-now', sentence: 'Remove an attachment before adding another.' },
  { id: 'transcript.chat-empty-message', state: 'not-now', sentence: 'Write an edit request first.' },
  { id: 'transcript.turn-no-changes', state: 'not-now', sentence: 'This turn has no saved changes to compare.' },
  { id: 'transcript.turn-busy', state: 'busy', sentence: 'Wait for this change to finish.' },
  { id: 'transcript.turn-compare-first', state: 'not-now', sentence: 'Compare edits before stepping back.', next: { label: 'Compare edits' } },
  { id: 'transcript.turn-stepped-back', state: 'not-now', sentence: 'This change has already been stepped back.' },
  { id: 'transcript.turn-other-project', state: 'not-now', sentence: 'Open the project that owns this change.' },
  { id: 'transcript.turn-no-request', state: 'not-now', sentence: 'There is no saved request to reuse.' },
]
