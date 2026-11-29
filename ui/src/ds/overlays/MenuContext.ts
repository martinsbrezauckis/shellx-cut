// What a menu panel tells its items: the size, the reserved columns (so labels line up), how to close the whole
// menu tree, how to re-place the panel after an inline group opened, and the submenu bookkeeping of the panel.
import { createContext, useContext } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import type { SubmenuIntent } from './menuModel'

export type MenuSize = 'sm' | 'md'

export interface MenuSubState {
  /** The id of the submenu that is open in this panel (at most one). */
  openId: string | null
  /** Open submenu `id`; `focus` puts focus on its first item (keyboard), else the pointer is in charge. */
  open(id: string, focus: boolean): void
  close(): void
  /** True when the submenu opened by the keyboard and its first item must take focus. */
  focusOnOpen: boolean
  intent: SubmenuIntent
}

export interface MenuContextValue {
  size: MenuSize
  /** A column for the check mark / radio dot and one for the icon are kept on EVERY item of the menu, so the
   * labels of items with and without them line up. */
  reserveMark: boolean
  reserveIcon: boolean
  /** Close the whole menu tree (a root menu, its submenus). */
  closeAll(): void
  /** Re-place the panel after its content changed in a way the size observer cannot know. */
  relayout(): void
  sub: MenuSubState
  level: number
  rootId: string
}

/** A section whose items are greyed for ONE reason: its line is drawn once at the top; each item points to it. */
export interface MenuSectionValue { id: string; answer: ControlAnswer }
export const MenuSectionContext = createContext<MenuSectionValue | null>(null)

export const MenuContext = createContext<MenuContextValue | null>(null)

export function useMenuContext(): MenuContextValue {
  const value = useContext(MenuContext)
  if (!value) throw new Error('A menu item must be drawn inside a Menu, a ContextMenu or a MenuPanel.')
  return value
}
