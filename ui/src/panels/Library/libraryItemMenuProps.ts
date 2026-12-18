import type { KeyboardEvent, MouseEvent } from 'react'

export function libraryItemMenuProps(
  id: string,
  onOpenMenu: (x: number, y: number, id: string) => void,
  onKeyboardKeyDown: (id: string, event: KeyboardEvent<HTMLElement>) => void,
) {
  return {
    'aria-keyshortcuts': 'Shift+F10 ContextMenu',
    onKeyDown(event: KeyboardEvent<HTMLElement>) {
      const menuKey = event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')
      if (event.target !== event.currentTarget || !menuKey) {
        onKeyboardKeyDown(id, event)
        return
      }
      event.preventDefault()
      const rect = event.currentTarget.getBoundingClientRect()
      onOpenMenu(rect.left + Math.min(24, rect.width / 2), rect.top + Math.min(24, rect.height / 2), id)
    },
    onContextMenu(event: MouseEvent<HTMLElement>) {
      event.preventDefault()
      onOpenMenu(event.clientX, event.clientY, id)
    },
  }
}
