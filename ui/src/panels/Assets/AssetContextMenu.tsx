import { ContextMenu } from '../../ds/overlays'
import { toast } from '../../ds/feedback'
import { Icon } from '../../icons'
import { useControl } from '../../lib/availability'

export interface AssetMenuTarget {
  id: string
  name: string
  kind?: string
  offline: boolean
  changed: boolean
  used: number
}

export interface AssetContextMenuState {
  x: number
  y: number
  assetId: string
}

interface AssetContextMenuProps {
  menu: AssetContextMenuState
  asset: AssetMenuTarget | null
  /** Files are being imported (a long job): every item waits for it. */
  importing: boolean
  onOpenSource: (assetId: string) => void
  onAddAtPlayhead: (assetId: string) => void
  onRelink: (assetId: string) => void
  onUseNew: (assetId: string) => void
  onRemove: (assetId: string) => void
  onClose: () => void
}

/** Exact-asset operations only. The menu is built for THIS card: Open in Source Monitor is not drawn for a
 * missing file or a kind without a monitor, Relink source is drawn only for a missing file. A missing source
 * can still be placed (the timeline shows an offline clip), as in the large editors. */
export default function AssetContextMenu({ menu, asset, importing, onOpenSource, onAddAtPlayhead, onRelink, onUseNew, onRemove, onClose }: AssetContextMenuProps) {
  const supportsSource = asset?.kind === 'video' || asset?.kind === 'audio' || asset?.kind === 'image'
  // An item that is not drawn registers nothing for the agent: its conditions are only given when it is drawn.
  const open = useControl('asset-ctx', { 'operation.running': !!asset && supportsSource && !asset.offline && !asset.changed && importing, 'source.changed': !!asset?.changed })
  const add = useControl('asset-ctx', { 'operation.running': !!asset && importing })
  const relink = useControl('asset-ctx', { 'operation.running': !!asset && (asset.offline || asset.changed) && importing })
  const useNew = useControl('asset-ctx', { 'operation.running': !!asset && asset.changed && importing })
  const remove = useControl('asset-ctx', { 'operation.running': !!asset && importing, 'library.assets-in-use': (asset?.used ?? 0) > 0 })
  if (!asset) return null
  return (
    <ContextMenu
      at={{ x: menu.x, y: menu.y }}
      label={`Asset ${asset.name}`}
      onClose={() => onClose()}
      // Every item waits for the same reason: the menu is not drawn and the person hears the sentence.
      onEmpty={(info) => { if (info.answer) toast.show({ tone: 'info', text: info.answer.reason, key: `menu|${info.answer.rule}` }) }}
      data-cut-asset-menu=""
      // `onOpenSource` centrally delays the modal mount until this native click has settled, so the guarded
      // open is scheduled before the menu retires.
      items={[
        supportsSource && !asset.offline && { label: 'Open in Source Monitor', icon: <Icon name="screenPlay" size={14} />, availability: open, onSelect: () => onOpenSource(asset.id), 'data-cut-action': 'asset-ctx', 'data-cut-asset-ctx': 'asset-open-source' },
        { label: 'Add at playhead', icon: <Icon name="plus" size={14} />, availability: add, onSelect: () => onAddAtPlayhead(asset.id), 'data-cut-action': 'asset-ctx', 'data-cut-asset-ctx': 'asset-add-playhead' },
        (asset.offline || asset.changed) && { label: 'Relink source…', icon: <Icon name="link" size={14} />, availability: relink, onSelect: () => onRelink(asset.id), 'data-cut-action': 'asset-ctx', 'data-cut-asset-ctx': 'asset-relink' },
        asset.changed && { label: 'Use the new file…', icon: <Icon name="check" size={14} />, availability: useNew, onSelect: () => onUseNew(asset.id), 'data-cut-action': 'asset-ctx', 'data-cut-asset-ctx': 'asset-use-new' },
        { type: 'separator' },
        { label: 'Remove from project…', danger: true, icon: <Icon name="trash" size={14} />, availability: remove, onSelect: () => onRemove(asset.id), 'data-cut-action': 'asset-ctx', 'data-cut-asset-ctx': 'asset-remove' },
      ]}
    />
  )
}
