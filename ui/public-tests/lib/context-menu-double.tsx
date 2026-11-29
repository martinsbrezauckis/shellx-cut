// In-flow double of the shared ContextMenu for server-render tests (see context-menu-double-loader.mjs).
import { createElement as h, type ReactNode } from 'react'
import { MenuPanel } from '../../src/ds/overlays/MenuPanel'
import { menuColumns, menuCommonGrey, renderEntries, usableCount, type MenuEntry, type MenuItemSpec } from '../../src/ds/overlays/menuEntries'

/** A fly-out or inline group opens on demand, so its rows are not in a server render. The double draws the parent row, then
 * its children right after it (the structure is asserted separately from the entries' own data-cut-ctx keys). */
function flat(entries: readonly MenuEntry[]): MenuEntry[] {
  const out: MenuEntry[] = []
  for (const entry of entries) {
    if (entry && (entry.type === 'submenu' || entry.type === 'group')) {
      const { items, ...parent } = entry
      out.push({ ...parent, type: undefined, label: entry.label } as MenuEntry, ...flat(items))
    } else out.push(entry)
  }
  return out
}

export const DEFAULT_CONTEXT_MENU_LABEL = 'Context menu'
export const useContextMenu = () => { throw new Error('not used by the menu tests') }

export function ContextMenu({ items, children, starting, label = DEFAULT_CONTEXT_MENU_LABEL, onClose: _onClose, at: _at, ...data }: {
  items?: readonly MenuEntry[]; children?: ReactNode; starting?: MenuItemSpec; label?: string; onClose?: unknown; at?: unknown
  [attribute: `data-${string}`]: string | number | boolean | undefined
}) {
  const usable = items ? usableCount(flat(items)) : 1
  const shared = items ? menuCommonGrey(items) : null
  const useStarting = !!items && (usable === 0 || shared !== null) && starting !== undefined
  const drawn = useStarting ? [starting as MenuEntry] : items ? flat(items) : undefined
  if (items && !useStarting && (usable === 0 || shared !== null)) return null
  const columns = drawn ? menuColumns(drawn) : { reserveMark: false, reserveIcon: false }
  return h(MenuPanel, { ...data, label, size: 'md', reserveMark: columns.reserveMark, reserveIcon: columns.reserveIcon }, drawn ? renderEntries(drawn) : children)
}
