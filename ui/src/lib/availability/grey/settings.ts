import type { GreyRule } from '../types'

// Greying rules of WP18 Settings. Owned by that package lane; ids start with
// 'settings.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
// Each lane of the package appends only inside its own begin/end pair, so the
// merge of the two lanes is a plain append.
export const settingsGreyRules: readonly GreyRule[] = [
  // wp18a begin
  { id: 'settings.machine-check-running', state: 'busy', sentence: 'Wait for the machine check to finish.' },
  { id: 'settings.health-check-running', state: 'busy', sentence: 'Wait for the health check to finish.' },
  { id: 'settings.health-check-needed', state: 'not-now', sentence: 'Run the health check to find missing cache.', next: { label: 'Check again' } },
  { id: 'settings.cache-task-running', state: 'busy', sentence: 'Wait for the cache task to finish.', next: { label: 'Cancel cache task' } },
  { id: 'settings.cache-nothing-missing', state: 'not-now', sentence: 'Nothing needs rebuilding.' },
  { id: 'settings.stt-already-default', state: 'not-now', sentence: 'This is already the default caption model.' },
  { id: 'settings.export-folder-default', state: 'not-now', sentence: 'Exports already go to each project folder.' },
  { id: 'settings.export-folder-unavailable', state: 'not-now', sentence: 'Open a project or choose an available export folder first.' },
  { id: 'settings.agent-details-loading', state: 'busy', sentence: 'Wait for the connection details to load.' },
  // wp18a end
  // wp18b begin
  { id: 'settings.keymap-unchanged', state: 'not-now', sentence: 'No shortcuts have changed.' },
  { id: 'settings.keymap-no-style', state: 'not-now', sentence: 'Choose a shortcut style first.' },
  { id: 'settings.keymap-no-profile', state: 'not-now', sentence: 'Paste a shortcut profile first.' },
  // wp18b end
  // release 0.6.200: Linux packages are updated outside the app
  { id: 'settings.updates-by-package-manager', state: 'not-now', sentence: 'Linux updates come as deb or rpm packages.' },
]
