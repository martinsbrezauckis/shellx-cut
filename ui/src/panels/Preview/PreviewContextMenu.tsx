import { useCallback, useEffect, useRef, useState, type RefObject } from 'react'
import { IconButton } from '../../ds/controls'
import { ContextMenu } from '../../ds/overlays'
import { Icon } from '../../icons'
import { runUserVerb } from '../../lib/userActionFeedback'
import type { ActiveVideo } from './model'

interface PreviewContextMenuProps {
  monitorRef: RefObject<HTMLDivElement | null>
  video: ActiveVideo | null
  hasProject: boolean
  playheadMs: number
  onSeek: (atMs: number) => void
}

interface MenuState {
  at: { x: number; y: number } | null
  anchor: Element | null
  video: ActiveVideo | null
  atMs: number
  by: 'pointer' | 'keyboard'
}

/** Monitor context routes preserve the base clip identity captured at the
 * click. A black/gap monitor never guesses an asset from a different layer.
 *
 * The menu is built FOR what is under the playhead (GREYING.md): with no base
 * clip there, "Open base source" and "Seek to base clip start" are not offered;
 * with no project there is nothing to offer, so neither the menu nor its button
 * is drawn. */
export default function PreviewContextMenu({ monitorRef, video, hasProject, playheadMs, onSeek }: PreviewContextMenuProps) {
  const [menu, setMenu] = useState<MenuState | null>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const openMenu = useCallback((state: Pick<MenuState, 'at' | 'anchor' | 'by'>) => {
    setMenu({ ...state, video, atMs: Math.max(0, Math.round(playheadMs)) })
  }, [playheadMs, video])
  useEffect(() => {
    const monitor = monitorRef.current
    if (!monitor) return
    const onContextMenu = (event: MouseEvent) => {
      event.preventDefault()
      if (hasProject) openMenu({ at: { x: event.clientX, y: event.clientY }, anchor: null, by: 'pointer' })
    }
    monitor.addEventListener('contextmenu', onContextMenu)
    return () => monitor.removeEventListener('contextmenu', onContextMenu)
  }, [monitorRef, openMenu, hasProject])
  if (!hasProject) return null

  const source = menu?.video ?? null

  return <>
    <IconButton
      ref={triggerRef}
      className="pv-context-trigger"
      data-cut-preview-menu-button
      label="More Preview actions"
      icon={<Icon name="moreH" size={16} />}
      aria-haspopup="menu"
      aria-expanded={!!menu}
      onClick={() => openMenu({ at: null, anchor: triggerRef.current, by: 'keyboard' })}
    />
    {menu && (
      <ContextMenu
        at={menu.at ?? undefined}
        anchor={menu.anchor}
        scopeElement={monitorRef.current}
        openedBy={menu.by}
        label="Preview menu"
        items={[
          { type: 'label', label: `Preview · ${menu.atMs}ms` },
          source && {
            label: 'Open base source',
            icon: <Icon name="screenPlay" size={14} />,
            'data-cut-preview-ctx': 'preview-open-source',
            onSelect: () => {
              // Let the menu click finish after its backdrop unmounts. Mounting the
              // blocking Source Monitor in the same pointer dispatch can turn the
              // release into a click-through dismissal on desktop WebViews.
              requestAnimationFrame(() => {
                document.dispatchEvent(new CustomEvent('cut:open-source-monitor', { detail: { asset: source.assetId, at_ms: source.srcMs } }))
              })
            },
          },
          source && {
            label: 'Seek to base clip start',
            icon: <Icon name="marker" size={14} />,
            'data-cut-preview-ctx': 'preview-seek-clip-start',
            onSelect: () => onSeek(source.startMs),
          },
          {
            label: 'Add marker here',
            icon: <Icon name="marker" size={14} />,
            'data-cut-preview-ctx': 'preview-add-marker',
            onSelect: () => {
              void runUserVerb('edit.add_marker', { at_ms: menu.atMs, label: `m @ ${menu.atMs}ms`, rationale: 'add marker from Preview menu' }, 'Could not add a marker.')
            },
          },
        ]}
        data-cut-preview-menu
        onClose={() => setMenu(null)}
      />
    )}
  </>
}
