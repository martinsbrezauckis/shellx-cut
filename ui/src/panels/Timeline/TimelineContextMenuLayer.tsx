import type { TimelineProps } from './index'
import ClipContextMenu from './ClipContextMenu'
import TimelineSurfaceContextMenu from './TimelineSurfaceContextMenu'
import TimelineTrackContextMenu from './TimelineTrackContextMenu'
import { linkedSiblings, type LaidItem } from './layout'
import { clickInside, menuTargets } from './clipMenuFacts'
import type { useTimelineClipActions } from './useTimelineClipActions'
import type { useTimelineContextMenus } from './useTimelineContextMenus'

type TimelineMenuActions = Pick<ReturnType<typeof useTimelineClipActions>,
  | 'addTrack'
  | 'removeItemById'
  | 'removeTrackById'
  | 'splitItemAt'
  | 'fadeItem'
  | 'trimItemTo'
  | 'reverseItem'
  | 'freezeItem'
  | 'stabilizeItem'
  | 'speedItem'
  | 'crossfadeAdjacent'
  | 'muteItem'
  | 'cleanVoiceItem'
  | 'blurFacesItem'
  | 'detachAudioItem'
  | 'splitEditItem'
  | 'replaceClipSource'
  | 'fitToFillAdjacent'
  | 'nestSelection'
  | 'deleteSelection'
>
/** The one duplicate route (wp12b's `duplicateClips`, also Ctrl/Cmd+D): duplicates the clips in the order given. */
type DuplicateRoute = { duplicateClips: (clipIds: string[]) => unknown }

interface TimelineContextMenuLayerProps {
  timeline: TimelineProps
  allItems: LaidItem[]
  durationMs: number
  menus: ReturnType<typeof useTimelineContextMenus>
  actions: TimelineMenuActions & DuplicateRoute
  onPasteAttributes: (targetIds: string[]) => void
  onOpenTrim: (itemId: string, x: number, y: number) => void
  /** Bring media in (the empty timeline's button). Absent: the lane menu draws no Import row. */
  onImport?: () => void
}

/** Render-only owner for context surfaces. Timeline keeps gesture state and
 * action dispatch; this layer keeps their menu-specific prop wiring bounded. */
export default function TimelineContextMenuLayer({
  timeline,
  allItems,
  durationMs,
  menus,
  actions,
  onPasteAttributes,
  onOpenTrim,
  onImport,
}: TimelineContextMenuLayerProps) {
  const { clipMenu, surfaceMenu, assetPick, setAssetPick } = menus
  // A right-click on a clip that is in the selection opens the menu for the WHOLE selection: each action below runs on every
  // selected clip it fits (INFERRED from the desktop convention, not in EDITOR-CONVENTIONS). A clip outside the selection was
  // selected first by the context-menu hook, so the selection is then that one clip. Copy and Cut keep the clicked clip
  // (the clipboard holds one clip); targeted actions of one place (J/L cut, Replace, Fit) stay on the clicked clip.
  const selection = timeline.selectedClipIds
  const targetsOf = (itemId: string, accepts: (item: LaidItem) => boolean = () => true) => menuTargets(itemId, selection, allItems, accepts)
  const eachTarget = (accepts: (item: LaidItem) => boolean, run: (item: LaidItem) => void) => (itemId: string) =>
    targetsOf(itemId, accepts).forEach(run)
  const isMedia = (i: LaidItem) => i.contentClass === 'video' || i.contentClass === 'audio' || i.contentClass === 'still'
  const isVideoAudio = (i: LaidItem) => i.contentClass === 'video' || i.contentClass === 'audio'
  const isVideo = (i: LaidItem) => i.contentClass === 'video'
  const multi = (itemId: string) => selection.length > 1 && selection.includes(itemId)
  const removeTargets = (itemId: string, ripple: boolean) => (multi(itemId) ? actions.deleteSelection(ripple) : actions.removeItemById(itemId, ripple))
  /** One cut per selected clip that holds the click point; a video clip and its linked audio are cut together by the action, once. */
  const splitTargets = (itemId: string, atMs: number) => {
    const seen = new Set<string>()
    for (const target of targetsOf(itemId, (i) => i.kind !== 'gap' && i.kind !== 'caption')) {
      if (seen.has(target.id) || (target.id !== itemId && !clickInside(target, atMs))) continue
      seen.add(target.id)
      for (const partner of linkedSiblings(target, allItems)) seen.add(partner.id)
      actions.splitItemAt(target.id, atMs)
    }
  }
  return <>
    {clipMenu && <ClipContextMenu
      menu={clipMenu}
      project={timeline.project}
      allItems={allItems}
      playheadMs={timeline.playheadMs}
      selectedClipIds={timeline.selectedClipIds}
      assetPick={assetPick}
      setAssetPick={setAssetPick}
      clipboardHasContent={timeline.clipboardHasContent}
      onPasteAttributes={onPasteAttributes}
      onOpenTrim={onOpenTrim}
      onClose={() => menus.setClipMenu(null)}
      onCopyClip={timeline.onCopyClip}
      onCutClip={timeline.onCutClip}
      onSelect={timeline.onSelect}
      onSeek={timeline.onSeek}
      removeItemById={removeTargets}
      splitItemAt={splitTargets}
      fadeItem={(itemId, which) => eachTarget(isMedia, (i) => actions.fadeItem(i.id, which))(itemId)}
      trimItemTo={(itemId, edge, atMs) => eachTarget((i) => isVideoAudio(i) && (i.id === itemId || clickInside(i, atMs)), (i) => actions.trimItemTo(i.id, edge, atMs))(itemId)}
      reverseItem={eachTarget(isVideoAudio, (i) => actions.reverseItem(i.id))}
      freezeItem={eachTarget(isVideo, (i) => actions.freezeItem(i.id))}
      stabilizeItem={eachTarget(isVideo, (i) => actions.stabilizeItem(i.id))}
      speedItem={(itemId, factor) => eachTarget(isVideoAudio, (i) => actions.speedItem(i.id, factor))(itemId)}
      crossfadeAdjacent={eachTarget(isMedia, (i) => actions.crossfadeAdjacent(i.id))}
      muteItem={eachTarget(isVideoAudio, (i) => actions.muteItem(i.id))}
      cleanVoiceItem={eachTarget(isVideoAudio, (i) => actions.cleanVoiceItem(i.id))}
      blurFacesItem={(itemId, atMs) => eachTarget((i) => i.contentClass === 'video' || i.contentClass === 'still', (i) => actions.blurFacesItem(i.id, atMs))(itemId)}
      detachAudioItem={(itemId) => { for (const target of targetsOf(itemId, isVideo)) void actions.detachAudioItem(target.id) }}
      duplicateItem={(itemId) => { void actions.duplicateClips(targetsOf(itemId, isMedia).map((target) => target.id)) }}
      splitEditItem={actions.splitEditItem}
      replaceClipSource={actions.replaceClipSource}
      fitToFillAdjacent={actions.fitToFillAdjacent}
      nestSelection={actions.nestSelection}
    />}

    {surfaceMenu && (surfaceMenu.kind === 'track' || surfaceMenu.kind === 'locked' ? (
      <TimelineTrackContextMenu
        menu={surfaceMenu}
        project={timeline.project}
        allItems={allItems}
        onSelect={timeline.onSelect}
        onRemoveTrack={actions.removeTrackById}
        onClose={() => menus.setSurfaceMenu(null)}
      />
    ) : (
      <TimelineSurfaceContextMenu
        menu={surfaceMenu}
        project={timeline.project}
        allItems={allItems}
        clipboardClipId={timeline.clipboardClipId}
        clipboardKind={timeline.clipboardKind}
        durationMs={durationMs}
        onSeek={timeline.onSeek}
        onExportRange={timeline.onExportRange}
        onAddTrack={actions.addTrack}
        onPasteAt={(atMs, trackId) => timeline.onPasteClip({ atMs, trackId })}
        onImport={onImport}
        onClose={() => menus.setSurfaceMenu(null)}
      />
    ))}
  </>
}
