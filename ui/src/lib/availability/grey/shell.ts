import type { GreyRule } from '../types'

// Greying rules of WP11 App shell, app-level components, overlays. Owned by that package lane; ids start with
// 'shell.'. A condition another package also has belongs in common.ts.
// Read the greying contract (GREYING.md) before adding one: most conditions
// need no rule (the control simply works, the place offers its starting
// action, or a group sentence covers it).
export const shellGreyRules: readonly GreyRule[] = [
  { id: 'shell.tools-stayed-off', state: 'not-now', sentence: 'These tools stayed off because they stopped working last time.', next: { label: 'Load these tools' } },
  { id: 'shell.manual-conditional', state: 'not-now', sentence: 'This warning appears only after an export check.' },
]
