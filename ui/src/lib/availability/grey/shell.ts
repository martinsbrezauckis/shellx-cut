import type { GreyRule } from '../types'

// Rules for App shell, app-level components, overlays use the `shell.` prefix.
// Rules shared with other screens live in common.ts.
export const shellGreyRules: readonly GreyRule[] = [
  { id: 'shell.tools-stayed-off', state: 'not-now', sentence: 'These tools stayed off because they stopped working last time.', next: { label: 'Load these tools' } },
  { id: 'shell.manual-conditional', state: 'not-now', sentence: 'This warning appears only after an export check.' },
]
