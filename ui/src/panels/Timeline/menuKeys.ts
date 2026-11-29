// menuKeys.ts: the text of a keyboard shortcut in a menu row, for the system the person is on.
//
//   menuKey('Mod+C')      -> 'Ctrl+C' (Windows, Linux)  |  '⌘C' (macOS)
//   menuKey('Mod+Alt+V')  -> 'Ctrl+Alt+V'               |  '⌘⌥V'
//   menuKey('Alt+Delete') -> 'Alt+Del'                  |  '⌥Del'
//
// One helper for every menu of the timeline, so a Windows person never reads a Mac glyph (the old menus wrote
// '⌘C' as plain text on every system).
export type MenuKeyPlatform = 'mac' | 'other'

const MAC: Record<string, string> = { mod: '⌘', cmd: '⌘', alt: '⌥', shift: '⇧', ctrl: '⌃' }
const OTHER: Record<string, string> = { mod: 'Ctrl', cmd: 'Ctrl', alt: 'Alt', shift: 'Shift', ctrl: 'Ctrl' }

export function detectMenuKeyPlatform(): MenuKeyPlatform {
  const nav = typeof navigator === 'undefined' ? null : navigator
  const text = `${nav?.platform ?? ''} ${nav?.userAgent ?? ''}`
  return /\b(Mac|iPhone|iPad)/i.test(text) ? 'mac' : 'other'
}

export function menuKey(combo: string, platform: MenuKeyPlatform = detectMenuKeyPlatform()): string {
  const parts = combo.split('+').filter(Boolean)
  const named = parts.map((part) => {
    const key = part.toLowerCase()
    const modifier = (platform === 'mac' ? MAC : OTHER)[key]
    if (modifier) return modifier
    if (key === 'delete' || key === 'del') return 'Del'
    return part.length === 1 ? part.toUpperCase() : part
  })
  return platform === 'mac' ? named.join('') : named.join('+')
}
