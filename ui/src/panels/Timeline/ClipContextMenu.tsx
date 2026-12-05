import type { Dispatch, SetStateAction } from 'react'
import type { Project } from '../../lib/client'
import { useOfflineMedia } from '../../app/OfflineMediaContext'
import { ContextMenu } from '../../ds/overlays'
import { Icon } from '../../icons'
import { useAvailability } from '../../lib/availability'
import { useControl } from '../../lib/availability/Greying'
import { linkedSiblings, sourceFrameMatch, type LaidItem } from './layout'
import GeneratedOverlayContextMenu from './GeneratedOverlayContextMenu'
import {
  adjacentGapSlot,
  assetMediaKind,
  type AssetPickMode,
  clipContextMenuContract,
  isContiguousRun,
} from './ClipContextMenuModel'
import {
  audioEntries, clipboardEntries, pictureEntries, sourceEntries, speedEntries, transitionEntries,
} from './ClipContextMenuSections'
import {
  conditionsOf, firstRule, linkedPartnerRule, matchFrameRule, menuTargets, nestRule, otherSourceRule, revealFileRule, revealRule,
  speedRampRule, splitPointRule, trimPointRule,
} from './clipMenuFacts'
import { menuKey } from './menuKeys'
import { openMatchedSource, sourceRevealActions } from './sourceRevealActions'

export type ClipMenuState = { x: number; y: number; itemId: string; atMs: number }
export type { AssetPickMode } from './ClipContextMenuModel'

interface ClipContextMenuProps {
  menu: ClipMenuState
  project: Project | null
  allItems: LaidItem[]
  playheadMs?: number
  selectedClipIds: string[]
  assetPick: AssetPickMode | null
  setAssetPick: Dispatch<SetStateAction<AssetPickMode | null>>
  clipboardHasContent: boolean
  onClose: () => void
  onCopyClip: (clipId: string) => boolean
  onCutClip: (clipId: string) => void
  onPasteAttributes: (targetIds: string[]) => void
  onOpenTrim: (itemId: string, x: number, y: number) => void
  onSelect: (clipIds: string[]) => void
  onSeek: (atMs: number) => void
  removeItemById: (itemId: string, ripple: boolean) => void | Promise<void>
  splitItemAt: (itemId: string, atMs: number) => void
  fadeItem: (itemId: string, which: 'in' | 'out') => void
  trimItemTo: (itemId: string, edge: 'start' | 'end', atMs: number) => void
  reverseItem: (itemId: string) => void
  freezeItem: (itemId: string) => void
  stabilizeItem: (itemId: string) => void
  speedItem: (itemId: string, factor: number) => void
  crossfadeAdjacent: (itemId: string) => void
  muteItem: (itemId: string) => void
  cleanVoiceItem: (itemId: string) => void
  blurFacesItem: (itemId: string, atMs: number) => void
  detachAudioItem: (itemId: string) => void | Promise<void>
  splitEditItem: (itemId: string, kind: 'j' | 'l') => void | Promise<void>
  replaceClipSource: (itemId: string, asset: string) => void
  fitToFillAdjacent: (itemId: string, asset: string) => void | Promise<void>
  nestSelection: () => void | Promise<void>
  /** Duplicate clip (`edit.duplicate`). Absent until the timeline registers it: the row is not drawn. */
  duplicateItem?: (itemId: string) => void | Promise<void>
}

const icon = (name: Parameters<typeof Icon>[0]['name']) => <Icon name={name} size={14} />

/** The clip menu: built FOR the clip that was right-clicked (GREYING.md P3, form i). A kind it never applies to is not drawn;
 * the clipboard family and the rows that apply but cannot run now are greyed with their reason. A clip inside the selection
 * opens the menu for the whole selection (the Layer maps each action onto every selected clip). */
export default function ClipContextMenu(props: ClipContextMenuProps) {
  const { menu, allItems, onClose, onSelect, onSeek, removeItemById, splitItemAt } = props
  const it = allItems.find((i) => i.id === menu.itemId)
  if (!it) return null
  const contract = clipContextMenuContract(it, allItems)
  if (contract.surface === 'none') return null
  if (contract.contentClass === 'title' || contract.contentClass === 'shape') {
    return <GeneratedOverlayContextMenu
      item={it}
      menu={menu}
      playheadMs={props.playheadMs}
      onClose={onClose}
      onSelect={onSelect}
      removeItemById={removeItemById}
      splitItemAt={splitItemAt}
    />
  }
  if (contract.surface === 'caption') {
    return <ContextMenu
      at={{ x: menu.x, y: menu.y }}
      label="Caption menu"
      items={[
      { label: 'Edit text & style…', icon: icon('captions'), 'data-cut-ctx': 'caption-edit', title: 'Edit this caption’s text and style in the Inspector', onSelect: () => onSelect([menu.itemId]) },
      { label: 'Seek to caption', icon: icon('marker'), 'data-cut-ctx': 'caption-seek', title: 'Move the playhead to the start of this caption', onSelect: () => onSeek(it.startMs) },
      { type: 'separator' },
      { label: 'Remove caption', icon: icon('rippleDelete'), shortcut: menuKey('Delete'), danger: true, 'data-cut-ctx': 'remove', onSelect: () => { void removeItemById(menu.itemId, true) } },
    ]}
      onClose={() => onClose()}
      data-cut-clip-menu=""
      data-cut-clip-kind="caption"
      data-cut-context-clip={menu.itemId}
    />
  }
  return <MediaClipMenu {...props} it={it} />
}

function MediaClipMenu({
  menu, project, allItems, playheadMs = 0, selectedClipIds, assetPick, setAssetPick, clipboardHasContent, onClose, onCopyClip, onCutClip,
  onPasteAttributes, onOpenTrim, removeItemById, splitItemAt, fadeItem, trimItemTo, reverseItem, freezeItem, stabilizeItem,
  speedItem, crossfadeAdjacent, muteItem, cleanVoiceItem, blurFacesItem, detachAudioItem, splitEditItem, replaceClipSource,
  fitToFillAdjacent, nestSelection, duplicateItem, it,
}: ClipContextMenuProps & { it: LaidItem }) {
  const { offlineAssetIds, changedAssetIds } = useOfflineMedia()
  const desktop = useAvailability('shell.desktop')
  const contract = clipContextMenuContract(it, allItems)
  const tracks = project?.tracks ?? []
  const cutMs = menu.atMs
  const isAudio = contract.contentClass === 'audio'

  // Facts, once, for every row.
  const targets = menuTargets(menu.itemId, selectedClipIds, allItems)
  const linked = firstRule(targets.map((target) => linkedPartnerRule(target, allItems, tracks)))
  const hasVideoSeam = contract.allowsSplitEdit && allItems.some((a) =>
    a.trackId === it.trackId && a.kind === 'video' && a.id !== it.id &&
    (a.startMs === it.startMs + it.durMs || a.startMs + a.durMs === it.startMs),
  )
  const removesLinkedAudio = contract.contentClass === 'video' && linkedSiblings(it, allItems).length === 1
  const sourceAssets = Object.entries(project?.assets ?? {}).filter(([id, asset]) => {
    if (id === it.asset) return false
    const mediaKind = assetMediaKind(asset)
    return isAudio ? mediaKind === 'audio' || mediaKind === 'other' : mediaKind === 'video' || mediaKind === 'image' || mediaKind === 'other'
  })
  const fitSlot = adjacentGapSlot(it, allItems)
  const nestSel = allItems.filter((i) => selectedClipIds.includes(i.id) && (i.kind === 'video' || i.kind === 'audio'))
  const nest = nestRule(nestSel.length, isContiguousRun(nestSel, allItems))
  const mappedFrame = contract.isFootage ? sourceFrameMatch(project, playheadMs, { clipId: it.id }) : null
  const frameOffline = !!mappedFrame?.source && offlineAssetIds.has(mappedFrame.source.asset)
  const frameChanged = !!mappedFrame?.source && changedAssetIds.has(mappedFrame.source.asset)
  const { sourceAssetId, sourceOffline, revealInSurface, revealSourceFile } = sourceRevealActions({
    allowsSourceEdits: contract.allowsSourceEdits,
    clipAssetId: it.asset,
    isRegistered: !!it.asset && !!project?.assets[it.asset],
    offline: !!it.asset && offlineAssetIds.has(it.asset),
    onClose,
  })
  const subject = { streams: { audio: (it.asset ? project?.assets?.[it.asset]?.probe as { has_audio?: boolean } | undefined : undefined)?.has_audio } }
  const detachAvailability = useAvailability('editing.detach-audio', subject)
  const showDetach = contract.detachAudio.visibility === 'visible' && detachAvailability.state !== 'absent'
  const showAudio = contract.hasTimelineAudio || showDetach
  const ramp = contract.allowsSpeedEdits ? firstRule(targets.map((target) => speedRampRule(project, target))) : null
  const soundInside = showAudio && !contract.hasTimelineAudio ? 'timeline.detach-audio-first' : null

  // One answer per greyable row. A row that is not drawn passes no condition (so the agent never lists a control that is not on screen).
  const answers = {
    cut: useControl('clip-menu-cut', conditionsOf(linked)),
    pasteAttributes: useControl('clip-menu-paste-attributes', conditionsOf(clipboardHasContent ? null : 'timeline.clipboard-empty')),
    duplicate: useControl('clip-menu-duplicate', duplicateItem ? conditionsOf(linked) : {}),
    split: useControl('clip-menu-split', conditionsOf(splitPointRule(it, cutMs, playheadMs), linked)),
    trimStart: useControl('clip-menu-trim-start', conditionsOf(trimPointRule(it, cutMs), linked)),
    trimEnd: useControl('clip-menu-trim-end', conditionsOf(trimPointRule(it, cutMs), linked)),
    remove: useControl('clip-menu-remove', conditionsOf(linked)),
    removeGap: useControl('clip-menu-remove-gap', conditionsOf(linked)),
    half: useControl('clip-menu-speed-half', conditionsOf(ramp)),
    normal: useControl('clip-menu-speed-normal', conditionsOf(ramp)),
    double: useControl('clip-menu-speed-double', conditionsOf(ramp)),
    addTransition: useControl('clip-menu-add-transition', contract.addTransition.code === 'no-neighbour' ? conditionsOf('timeline.transition-needs-neighbour') : {}),
    gain: useControl('clip-menu-gain', conditionsOf(soundInside)),
    mute: useControl('clip-menu-mute', conditionsOf(soundInside)),
    cleanVoice: useControl('clip-menu-clean-voice', conditionsOf(soundInside)),
    matchFrame: useControl('match-frame', conditionsOf(matchFrameRule(mappedFrame, frameOffline, frameChanged))),
    revealProject: useControl('reveal-source-project', conditionsOf(contract.allowsSourceEdits ? revealRule(sourceAssetId) : null)),
    revealLibrary: useControl('reveal-source-library', conditionsOf(contract.allowsSourceEdits ? revealRule(sourceAssetId) : null)),
    revealFile: useControl('reveal-source-file', conditionsOf(contract.allowsSourceEdits && desktop.state !== 'absent' ? revealFileRule(sourceAssetId, sourceOffline) : null)),
    replace: useControl('clip-menu-replace', conditionsOf(contract.allowsSourceEdits ? otherSourceRule(sourceAssets.length) : null)),
    fit: useControl('clip-menu-fit-to-fill', conditionsOf(contract.allowsSourceEdits && fitSlot ? otherSourceRule(sourceAssets.length) : null)),
    nest: useControl('clip-menu-nest', conditionsOf(contract.allowsSourceEdits ? nest.rule : null)),
  }

  const openPanel = (event: string, detail?: unknown) => document.dispatchEvent(new CustomEvent(event, detail === undefined ? undefined : { detail }))
  return <ContextMenu
    at={{ x: menu.x, y: menu.y }}
    label={`${contract.contentClass[0].toUpperCase()}${contract.contentClass.slice(1)} clip menu`}
    size="sm"
    items={[
    ...clipboardEntries({
      answers,
      onCopy: () => { onCopyClip(menu.itemId) },
      onCut: () => onCutClip(menu.itemId),
      onPasteAttributes: () => onPasteAttributes(selectedClipIds.includes(menu.itemId) ? selectedClipIds : [menu.itemId]),
      onDuplicate: duplicateItem ? () => { void duplicateItem(menu.itemId) } : undefined,
    }),
    { type: 'separator' },
    {
      label: 'Split here', icon: icon('razor'), shortcut: menuKey('S'), 'data-cut-ctx': 'split', 'data-cut-action': 'clip-menu-split', availability: answers.split,
      title: 'Split this clip at the click point', onSelect: () => splitItemAt(menu.itemId, menu.atMs),
    },
    // J/L cuts stagger PICTURE vs SOUND at a seam: meaningless for title/shape renders, class-filtered, drawn only where a video cut touches this clip.
    hasVideoSeam && {
      label: 'J-cut (audio leads)', icon: icon('crossfade'), 'data-cut-ctx': 'split-edit-j',
      title: 'J-cut: start the next scene’s audio before its picture. The audio must be detached at the cut.', onSelect: () => { void splitEditItem(menu.itemId, 'j') },
    },
    hasVideoSeam && {
      label: 'L-cut (audio lags)', icon: icon('crossfade'), 'data-cut-ctx': 'split-edit-l',
      title: 'L-cut: continue this scene’s audio after its picture cuts away. The audio must be detached at the cut.', onSelect: () => { void splitEditItem(menu.itemId, 'l') },
    },
    { type: 'separator' },
    { label: 'Trim (slip / slide / roll)…', icon: icon('sliders'), 'data-cut-ctx': 'trim-tools', title: 'Slip, slide or roll: frame-accurate trim steppers (pro trim tools)', onSelect: () => onOpenTrim(menu.itemId, menu.x, menu.y) },
    {
      label: 'Trim start to here', icon: icon('collapseLeft'), 'data-cut-ctx': 'trim-start', 'data-cut-action': 'clip-menu-trim-start', availability: answers.trimStart,
      title: 'Remove everything before the click point', onSelect: () => trimItemTo(menu.itemId, 'start', menu.atMs),
    },
    {
      label: 'Trim end to here', icon: icon('collapseRight'), 'data-cut-ctx': 'trim-end', 'data-cut-action': 'clip-menu-trim-end', availability: answers.trimEnd,
      title: 'Remove everything after the click point', onSelect: () => trimItemTo(menu.itemId, 'end', menu.atMs),
    },
    { type: 'separator' },
    ...(contract.allowsSpeedEdits ? speedEntries({
      current: it.speed ?? 1,
      canFreeze: contract.allowsFreeze,
      ramp: { half: answers.half, normal: answers.normal, double: answers.double, custom: ramp },
      onSpeed: (factor) => speedItem(menu.itemId, factor),
      onReverse: () => reverseItem(menu.itemId),
      onFreeze: () => freezeItem(menu.itemId),
      onClose,
    }) : []),
    ...pictureEntries({
      allowsPictureTools: contract.allowsPictureTools,
      allowsColorAndCrop: contract.allowsColorAndCrop,
      showStabilize: contract.allowsStabilize,
      showPrivacy: contract.allowsPrivacyTools,
      onGrade: () => openPanel('cut:open-grade'),
      onTransform: () => openPanel('cut:open-layer'),
      onStabilize: () => stabilizeItem(menu.itemId),
      onBlurFaces: () => blurFacesItem(menu.itemId, menu.atMs),
    }),
    ...transitionEntries({
      transition: contract.addTransition,
      answers,
      onTransition: () => crossfadeAdjacent(menu.itemId),
      onFade: (which) => fadeItem(menu.itemId, which),
    }),
    ...audioEntries({
      show: showAudio,
      showDetach,
      detachIds: { 'data-cut-action': 'menu-detach-audio' },
      hasTimelineAudio: contract.hasTimelineAudio,
      answers,
      onDetach: () => { void detachAudioItem(menu.itemId) },
      onGain: () => openPanel('cut:open-drawer', 'mixer'),
      onMute: () => muteItem(menu.itemId),
      onCleanVoice: () => cleanVoiceItem(menu.itemId),
    }),
    ...sourceEntries({
      allowsSourceEdits: contract.allowsSourceEdits,
      showMatchFrame: !!mappedFrame,
      showRevealFile: desktop.state !== 'absent',
      showFit: !!fitSlot,
      showNest: nest.drawn,
      nestCount: nestSel.length,
      fitDurationMs: fitSlot?.duration_ms ?? null,
      sourceAssets,
      assetPick,
      setAssetPick,
      answers,
      matchFrame: mappedFrame,
      ids: { matchFrame: { 'data-cut-action': 'match-frame', availability: answers.matchFrame }, replaceAsset: { 'data-cut-ctx-replace-asset': '' }, fitAsset: { 'data-cut-ctx-fit-asset': '' } },
      itemId: menu.itemId,
      onMatchFrame: () => openMatchedSource(mappedFrame, onClose),
      onRevealInProject: () => revealInSurface('project'),
      onRevealInLibrary: () => revealInSurface('library'),
      onRevealSourceFile: revealSourceFile,
      onReplace: replaceClipSource,
      onFit: fitToFillAdjacent,
      onNest: nestSelection,
    }),
    { type: 'separator' },
    {
      label: 'Remove clip', icon: icon('rippleDelete'), shortcut: menuKey('Delete'), danger: true, 'data-cut-ctx': 'remove', 'data-cut-action': 'clip-menu-remove', availability: answers.remove,
      title: removesLinkedAudio ? 'Remove this clip and its linked audio, closing the gap' : 'Remove this clip and close the gap',
      onSelect: () => { void removeItemById(menu.itemId, true) },
    },
    {
      label: 'Remove, keep gap', icon: icon('liftDelete'), shortcut: menuKey('Alt+Delete'), 'data-cut-ctx': 'remove-gap', 'data-cut-action': 'clip-menu-remove-gap', availability: answers.removeGap,
      title: removesLinkedAudio ? 'Remove this clip and its linked audio, keeping the gap' : 'Remove this clip but keep the gap',
      onSelect: () => { void removeItemById(menu.itemId, false) },
    },
  ]}
    onClose={() => onClose()}
    data-cut-clip-menu=""
    data-cut-clip-kind={contract.contentClass}
  />
}
