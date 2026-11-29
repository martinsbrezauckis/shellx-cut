import type { ShortcutFilter, ShortcutGroup } from './keymapSettingsModel'

/** Which sentence the shortcut list shows when it has no row to draw.
 *  `changed` reads the greying rule (one condition, one sentence); the other two are place text. */
export type KeymapEmptyPlace = 'changed' | 'conflicts' | 'search'

export const KEYMAP_NO_CONFLICTS = 'No shortcuts conflict.'
export const KEYMAP_NO_MATCH = 'No shortcut matches this search.'

/** A filter alone (no search text, no area) that finds nothing answers "nothing changed" or
 *  "nothing conflicts"; every other empty result is a search that matched nothing. */
export function keymapEmptyPlace(query: string, group: ShortcutGroup, filter: ShortcutFilter): KeymapEmptyPlace {
  const bare = query.trim() === '' && group === 'all'
  if (bare && filter === 'changed') return 'changed'
  if (bare && filter === 'conflicts') return 'conflicts'
  return 'search'
}
