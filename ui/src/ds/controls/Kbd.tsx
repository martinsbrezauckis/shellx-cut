// Key cap (design 8.2 Key cap): a keyboard shortcut in a menu, a tooltip or the keymap editor.
//
//   <Kbd keys="Ctrl+K" />            two caps, read as "Ctrl+K"
//   <Kbd keys="⌘C" />                one cap (a site that already writes the glyph)
//
// Plain text for assistive technology (a cap is not a control); where it shows the shortcut
// of a control, that control carries the shortcut in its tooltip (Button / IconButton
// `shortcut`) and so in its description. `platform="mac"` writes the modifiers as glyphs.

import { cx } from '../base'

export type KbdPlatform = 'mac' | 'other'

const MAC: Record<string, string> = {
  cmd: '⌘', command: '⌘', meta: '⌘', ctrl: '⌃', control: '⌃', shift: '⇧', alt: '⌥', option: '⌥',
  enter: '↵', return: '↵', backspace: '⌫', delete: '⌦', esc: '⎋', escape: '⎋', tab: '⇥',
}
const ARROWS: Record<string, string> = { arrowup: '↑', arrowdown: '↓', arrowleft: '←', arrowright: '→' }

/** The caps of a shortcut string: split at "+" (a trailing "+" is the plus key itself). */
export function keyTokens(keys: string, platform: KbdPlatform = 'other'): string[] {
  return keys.split(/\+(?=.)/).map((token) => {
    const lower = token.trim().toLowerCase()
    return ARROWS[lower] ?? (platform === 'mac' ? MAC[lower] : undefined) ?? token.trim()
  }).filter((token) => token !== '')
}

export function Kbd({ keys, platform = 'other', className }: { keys: string; platform?: KbdPlatform; className?: string }) {
  const tokens = keyTokens(keys, platform)
  if (tokens.length <= 1) return <kbd className={cx('ds-kbd', className)}>{tokens[0] ?? ''}</kbd>
  return (
    <kbd className={cx('ds-kbd-keys', className)}>
      {tokens.map((token, index) => (
        <span key={`${token}-${index}`} className="ds-kbd-part">
          {index > 0 && <span className="ds-sr-only">+</span>}
          <kbd className="ds-kbd">{token}</kbd>
        </span>
      ))}
    </kbd>
  )
}
