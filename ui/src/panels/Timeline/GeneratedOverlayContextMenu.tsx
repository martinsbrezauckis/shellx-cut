import { ContextMenu } from '../../ds/overlays'
import { Icon } from '../../icons'
import { useControl } from '../../lib/availability/Greying'
import type { LaidItem, TimelineContentClass } from './layout'
import { splitPointRule } from './clipMenuFacts'
import { menuKey } from './menuKeys'

interface GeneratedOverlayContextMenuProps {
  item: LaidItem
  menu: { x: number; y: number; atMs: number }
  playheadMs?: number
  onClose: () => void
  onSelect: (clipIds: string[]) => void
  removeItemById: (itemId: string, ripple: boolean) => void | Promise<void>
  splitItemAt: (itemId: string, atMs: number) => void
}

const icon = (name: Parameters<typeof Icon>[0]['name']) => <Icon name={name} size={14} />

/**
 * The intentionally short menu for generated title and shape renders.
 *
 * Generated overlays have editing identity in their Inspector data, not in the
 * rendered media file. Their menu therefore only exposes selection/Inspector,
 * transform, split, and removal operations — no generic footage or clipboard
 * operations can accidentally sever that identity.
 */
export default function GeneratedOverlayContextMenu({
  item,
  menu,
  playheadMs = 0,
  onClose,
  onSelect,
  removeItemById,
  splitItemAt,
}: GeneratedOverlayContextMenuProps) {
  const kind = item.contentClass as Extract<TimelineContentClass, 'title' | 'shape'>
  const label = kind === 'shape' ? 'Shape' : 'Title'
  const splitRule = splitPointRule(item, menu.atMs, playheadMs)
  const split = useControl('overlay-menu-split', splitRule ? { [splitRule]: true } : {})
  return <ContextMenu
    at={{ x: menu.x, y: menu.y }}
    label={`${label} menu`}
    items={[
    {
      label: kind === 'shape' ? 'Edit shape…' : 'Edit title…', icon: icon('captions'), 'data-cut-ctx': 'overlay-edit',
      title: `Select this ${label.toLowerCase()} and open its Inspector controls`,
      onSelect: () => {
        onSelect([item.id])
        document.dispatchEvent(new CustomEvent('cut:open-ui-surface', { detail: { id: 'properties' } }))
      },
    },
    {
      label: 'Transform…', icon: icon('transform'), 'data-cut-ctx': 'transform', title: 'Open Transform / Layer for position, scale, and opacity',
      onSelect: () => { onSelect([item.id]); document.dispatchEvent(new CustomEvent('cut:open-layer')) },
    },
    {
      label: 'Split here', icon: icon('razor'), shortcut: menuKey('S'), 'data-cut-ctx': 'split', 'data-cut-action': 'overlay-menu-split', availability: split,
      title: 'Split this generated overlay at the click point',
      onSelect: () => splitItemAt(item.id, menu.atMs),
    },
    { type: 'separator' },
    {
      label: 'Remove', icon: icon('rippleDelete'), shortcut: menuKey('Delete'), danger: true, 'data-cut-ctx': 'remove',
      title: `Remove this ${label.toLowerCase()} and close the gap`,
      onSelect: () => { void removeItemById(item.id, true) },
    },
  ]}
    onClose={() => onClose()}
    data-cut-clip-menu=""
    data-cut-clip-kind={kind}
  />
}
