import { ContextMenu } from '../../ds/overlays'
import { Icon } from '../../icons'
import { useControl } from '../../lib/availability/Greying'
import { confirmAction } from '../../lib/tauri'
import type { Project } from '../../lib/client'
import { runUserVerb } from '../../lib/userActionFeedback'
import { useOfflineMedia } from '../../app/OfflineMediaContext'
import { sourceFrameMatch, type LaidItem } from './layout'
import { matchFrameRule } from './clipMenuFacts'
import { removeTrackState, type TimelineSurfaceMenuState } from './TimelineSurfaceMenuModel'

interface TimelineTrackContextMenuProps {
  menu: Extract<TimelineSurfaceMenuState, { kind: 'track' | 'locked' }>
  project: Project | null
  allItems: LaidItem[]
  onSelect: (clipIds: string[]) => void
  onRemoveTrack: (trackId: string, origin?: string) => void | Promise<void>
  onClose: () => void
}

const icon = (name: Parameters<typeof Icon>[0]['name']) => <Icon name={name} size={14} />

/** Track-header and locked-track context menu. A locked track gets the reduced menu: what is needed to unlock it,
 * to look at it and to inspect its clip (GREYING.md section 3, form i). Dense mixer and reorder controls remain
 * in the header; this menu only exposes discrete track operations. */
export default function TimelineTrackContextMenu({ menu, project, allItems, onSelect, onRemoveTrack, onClose }: TimelineTrackContextMenuProps) {
  const { offlineAssetIds, changedAssetIds } = useOfflineMedia()
  const track = project?.tracks.find((candidate) => candidate.id === menu.trackId) ?? null
  const mappedFrame = track && track.kind === 'video' ? sourceFrameMatch(project, menu.atMs, { trackId: track.id }) : null
  const offline = !!mappedFrame?.source && offlineAssetIds.has(mappedFrame.source.asset)
  const changed = !!mappedFrame?.source && changedAssetIds.has(mappedFrame.source.asset)
  const matchRule = matchFrameRule(mappedFrame, offline, changed)
  const match = useControl('match-frame-track', matchRule ? { [matchRule]: true } : {})
  const remove = removeTrackState(track, project?.tracks ?? [])
  // A locked track means no edit of its clips from any menu: removing it removes them, so the row greys with the unlock reason.
  const removeAnswer = useControl('track-menu-remove', remove.enabled && track?.locked ? { 'track.locked': true } : {})
  if (!track) return null
  const locked = menu.kind === 'locked'
  const item = locked && menu.itemId ? allItems.find((candidate) => candidate.id === menu.itemId) ?? null : null

  const toggleLock = () => {
    void runUserVerb('edit.track_lock', {
      track: track.id,
      on: !track.locked,
      rationale: `${track.locked ? 'unlock' : 'lock'} ${track.id} from track context menu`,
    }, `Could not ${track.locked ? 'unlock' : 'lock'} track ${track.id}.`)
  }
  const removeTrack = () => {
    void (async () => {
      if (!await confirmAction(`Remove track “${track.id}” and its clips?\n\nThis is destructive, but undo can restore the timeline change.`, { title: 'Remove track?', okLabel: 'Remove track', cancelLabel: 'Keep track' })) return
      await onRemoveTrack(track.id, project?.project_identity?.origin_path_sha256)
    })()
  }
  const openMatchFrame = () => {
    if (!mappedFrame?.source) return
    const source = mappedFrame.source
    requestAnimationFrame(() => {
      document.dispatchEvent(new CustomEvent('cut:open-source-monitor', { detail: { asset: source.asset, at_ms: source.srcMs } }))
    })
  }
  const label = locked ? `Locked track · ${track.id}` : `Track · ${track.id}`
  return <ContextMenu
    at={{ x: menu.x, y: menu.y }}
    label={label}
    items={[
    !!mappedFrame && {
      label: 'Match Frame', icon: icon('screenPlay'), 'data-cut-action': 'match-frame-track', 'data-cut-track-ctx': 'match-frame',
      availability: match, onSelect: openMatchFrame,
    },
    !!item && {
      label: 'Inspect clip', icon: icon('info'), 'data-cut-track-ctx': 'inspect', title: 'Select this locked clip for inspection; no edit is dispatched',
      onSelect: () => {
        onSelect([item.id])
        document.dispatchEvent(new CustomEvent('cut:open-ui-surface', { detail: { id: 'properties' } }))
      },
    },
    {
      label: track.locked ? 'Unlock track' : 'Lock track', icon: icon('lock'), 'data-cut-track-ctx': 'lock',
      title: `${track.locked ? 'Unlock' : 'Lock'} ${track.id}`, onSelect: toggleLock,
    },
    !locked && (track.kind === 'video' || track.kind === 'caption') && {
      label: track.visible === false ? 'Show track' : 'Hide track', icon: icon(track.visible === false ? 'redact' : 'eye'), 'data-cut-track-ctx': 'visibility',
      title: track.visible === false ? `Show ${track.id} in preview and export` : `Hide ${track.id} from preview and export`,
      onSelect: () => {
        void runUserVerb('edit.track_visible', {
          track: track.id,
          on: track.visible === false,
          rationale: `${track.visible === false ? 'show' : 'hide'} ${track.id} from track context menu`,
        }, `Could not change visibility for ${track.id}.`)
      },
    },
    !locked && track.kind === 'audio' && {
      label: track.muted ? 'Unmute track' : 'Mute track', icon: icon('mute'), 'data-cut-track-ctx': 'mute', title: track.muted ? `Unmute ${track.id}` : `Mute ${track.id}`,
      onSelect: () => {
        void runUserVerb('edit.mute', { track: track.id, on: !track.muted, rationale: `${track.muted ? 'unmute' : 'mute'} ${track.id} from track context menu` }, `Could not change mute for ${track.id}.`)
      },
    },
    !locked && track.kind === 'audio' && {
      label: track.solo ? 'Clear solo' : 'Solo track', icon: icon('audioClip'), 'data-cut-track-ctx': 'solo', title: track.solo ? `Clear solo on ${track.id}` : `Solo ${track.id}`,
      onSelect: () => {
        void runUserVerb('edit.solo', { track: track.id, on: !track.solo, rationale: `${track.solo ? 'clear solo on' : 'solo'} ${track.id} from track context menu` }, `Could not change solo for ${track.id}.`)
      },
    },
    // A base track is never removable: the row is not drawn (today's behaviour, decided).
    remove.enabled && { type: 'separator' },
    remove.enabled && { label: 'Remove track…', icon: icon('trash'), danger: true, 'data-cut-track-ctx': 'remove', 'data-cut-action': 'track-menu-remove', availability: removeAnswer, onSelect: removeTrack },
  ]}
    onClose={() => onClose()}
    {...(locked ? { 'data-cut-locked-track-menu': '' } : { 'data-cut-track-menu': '' })}
  />
}
