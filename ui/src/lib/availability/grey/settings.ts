import type { GreyRule } from '../types'

// Rules for Settings use the `settings.` prefix.
// Rules shared with other screens live in common.ts.
export const settingsGreyRules: readonly GreyRule[] = [
  // System checks, defaults and connections
  { id: 'settings.machine-check-running', state: 'busy', sentence: 'Wait for the machine check to finish.' },
  { id: 'settings.health-check-running', state: 'busy', sentence: 'Wait for the health check to finish.' },
  { id: 'settings.health-check-needed', state: 'not-now', sentence: 'Run the health check to find missing cache.', next: { label: 'Check again' } },
  { id: 'settings.cache-task-running', state: 'busy', sentence: 'Wait for the cache task to finish.', next: { label: 'Cancel cache task' } },
  { id: 'settings.cache-nothing-missing', state: 'not-now', sentence: 'Nothing needs rebuilding.' },
  { id: 'settings.stt-already-default', state: 'not-now', sentence: 'This is already the default caption model.' },
  { id: 'settings.export-folder-default', state: 'not-now', sentence: 'Exports already go to each project folder.' },
  { id: 'settings.export-folder-unavailable', state: 'not-now', sentence: 'Open a project or choose an available export folder first.' },
  { id: 'settings.agent-details-loading', state: 'busy', sentence: 'Wait for the connection details to load.' },
  // Keyboard shortcuts
  { id: 'settings.keymap-unchanged', state: 'not-now', sentence: 'No shortcuts have changed.' },
  { id: 'settings.keymap-no-style', state: 'not-now', sentence: 'Choose a shortcut style first.' },
  { id: 'settings.keymap-no-profile', state: 'not-now', sentence: 'Paste a shortcut profile first.' },
]
