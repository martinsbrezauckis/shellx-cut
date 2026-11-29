// The entries of the clip menu, one builder per group. Each takes the ANSWERS the menu computed (one `useControl` per
// greyable row, called in ClipContextMenu.tsx so the hook list is fixed) and returns shared-menu entries: nothing here
// decides what is grey, and no sentence is written here (the reasons come from the greying rules).
import type { Dispatch, ReactNode, SetStateAction } from 'react'
import type { MenuEntry } from '../../ds/overlays'
import type { Asset } from '../../lib/client'
import type { ControlAnswer } from '../../lib/availability'
import { Icon } from '../../icons'
import { assetBasename, assetMediaKind, type AssetPickMode, type ContextMenuActionState } from './ClipContextMenuModel'
import CustomSpeedMenuEditor from './CustomSpeedMenuEditor'
import type { SourceFrameMatch } from './layout'
import { menuKey } from './menuKeys'

const icon = (name: Parameters<typeof Icon>[0]['name']): ReactNode => <Icon name={name} size={14} />

export interface ClipboardEntryArgs {
  answers: { cut: ControlAnswer; pasteAttributes: ControlAnswer; duplicate: ControlAnswer }
  onCopy: () => void
  onCut: () => void
  onPasteAttributes: () => void
  /** Absent until the timeline registers Duplicate: the row is not drawn. */
  onDuplicate?: () => void
  duplicateKey?: string
}

export function clipboardEntries({ answers, onCopy, onCut, onPasteAttributes, onDuplicate, duplicateKey }: ClipboardEntryArgs): MenuEntry[] {
  return [
    { label: 'Copy', icon: icon('copy'), shortcut: menuKey('Mod+C'), 'data-cut-ctx': 'copy', title: 'Copy this clip', onSelect: onCopy },
    { label: 'Cut', icon: icon('cut'), shortcut: menuKey('Mod+X'), 'data-cut-ctx': 'cut', 'data-cut-action': 'clip-menu-cut', availability: answers.cut, title: 'Cut this clip — copy and remove it', onSelect: onCut },
    {
      label: 'Paste attributes…', icon: icon('paste'), shortcut: menuKey('Mod+Alt+V'), 'data-cut-ctx': 'paste-attributes', 'data-cut-action': 'clip-menu-paste-attributes',
      availability: answers.pasteAttributes, title: 'Paste the copied clip’s grade, transform, speed, volume and effects onto the selected clips', onSelect: onPasteAttributes,
    },
    !!onDuplicate && {
      label: 'Duplicate', icon: icon('copy'), shortcut: menuKey(duplicateKey ?? 'Mod+D'), 'data-cut-ctx': 'duplicate', 'data-cut-action': 'clip-menu-duplicate',
      availability: answers.duplicate, title: 'Put a copy right after this clip', onSelect: onDuplicate,
    },
  ]
}

export interface SpeedEntryArgs {
  current: number
  canFreeze: boolean
  /** The speed-ramp answer for the four speed rows (they share it). */
  ramp: { half: ControlAnswer; normal: ControlAnswer; double: ControlAnswer; custom: string | null }
  onSpeed: (factor: number) => void
  onReverse: () => void
  onFreeze: () => void
  onClose: () => void
}

export function speedEntries({ current, canFreeze, ramp, onSpeed, onReverse, onFreeze, onClose }: SpeedEntryArgs): MenuEntry[] {
  return [{
    type: 'submenu', label: 'Speed & time', icon: icon('speed'), 'data-cut-ctx': 'speed-time',
    items: [
      { label: '½× speed', icon: icon('speed'), 'data-cut-ctx': 'speed-half', 'data-cut-action': 'clip-menu-speed-half', availability: ramp.half, title: 'Slow to half speed', onSelect: () => onSpeed(0.5) },
      { label: '1× (normal)', icon: icon('speed'), 'data-cut-ctx': 'speed-normal', 'data-cut-action': 'clip-menu-speed-normal', availability: ramp.normal, title: 'Reset to normal speed', onSelect: () => onSpeed(1) },
      { label: '2× speed', icon: icon('speed'), 'data-cut-ctx': 'speed-double', 'data-cut-action': 'clip-menu-speed-double', availability: ramp.double, title: 'Speed up to twice normal speed', onSelect: () => onSpeed(2) },
      { type: 'row', label: 'Custom speed', render: () => <CustomSpeedMenuEditor current={current} rampRule={ramp.custom} onApply={onSpeed} onClose={onClose} /> },
      { label: 'Reverse', icon: icon('flip'), 'data-cut-ctx': 'reverse', title: 'Play the clip backward', onSelect: onReverse },
      canFreeze && { label: 'Freeze at first frame', icon: icon('keyframe'), 'data-cut-ctx': 'freeze', title: 'Hold the first frame for the clip’s duration; audio continues', onSelect: onFreeze },
    ],
  }]
}

export interface PictureEntryArgs {
  allowsPictureTools: boolean
  allowsColorAndCrop: boolean
  showStabilize: boolean
  showPrivacy: boolean
  onGrade: () => void
  onTransform: () => void
  onStabilize: () => void
  onBlurFaces: () => void
}

export function pictureEntries(a: PictureEntryArgs): MenuEntry[] {
  if (!a.allowsPictureTools) return []
  return [{
    type: 'submenu', label: 'Picture', icon: icon('grade'), 'data-cut-ctx': 'picture',
    items: [
      a.allowsColorAndCrop && { label: 'Color grade…', icon: icon('grade'), 'data-cut-ctx': 'color-grade', title: 'Open the Color tab to grade this clip', onSelect: a.onGrade },
      { label: 'Transform / crop…', icon: icon('transform'), 'data-cut-ctx': 'transform', title: 'Open Transform / Layer for position, scale, and opacity', onSelect: a.onTransform },
      a.showStabilize && { label: 'Stabilize', icon: icon('sliders'), 'data-cut-ctx': 'stabilize', title: 'Smooth out camera shake', onSelect: a.onStabilize },
      a.showPrivacy && { label: 'Blur faces', icon: icon('redact'), 'data-cut-ctx': 'blur-faces', title: 'Detect and blur every face at the cursor frame', onSelect: a.onBlurFaces },
    ],
  }]
}

export interface TransitionEntryArgs {
  transition: ContextMenuActionState
  answers: { addTransition: ControlAnswer }
  onTransition: () => void
  onFade: (which: 'in' | 'out') => void
}

export function transitionEntries({ transition, answers, onTransition, onFade }: TransitionEntryArgs): MenuEntry[] {
  return [{
    type: 'submenu', label: 'Transitions & fades', icon: icon('crossfade'), 'data-cut-ctx': 'transitions',
    items: [
      transition.visibility === 'visible' && {
        label: 'Add transition', icon: icon('crossfade'), 'data-cut-ctx': 'add-transition', 'data-cut-action': 'clip-menu-add-transition', availability: answers.addTransition,
        title: 'Cross-dissolve into the next clip', onSelect: onTransition,
      },
      { label: 'Fade in (0.5s)', icon: icon('effect'), 'data-cut-ctx': 'fade-in', title: 'Fade in over 0.5 seconds', onSelect: () => onFade('in') },
      { label: 'Fade out (0.5s)', icon: icon('effect'), 'data-cut-ctx': 'fade-out', title: 'Fade out over 0.5 seconds', onSelect: () => onFade('out') },
    ],
  }]
}

export interface AudioEntryArgs {
  /** Whether the Audio fly-out is drawn at all (a clip with sound, or footage whose sound can be detached). */
  show: boolean
  /** Detach audio is drawn (video footage whose source has sound or is unknown). */
  showDetach: boolean
  /** Gain, Mute and Clean voice are about THIS clip's sound but need it on its own audio clip. */
  hasTimelineAudio: boolean
  answers: { gain: ControlAnswer; mute: ControlAnswer; cleanVoice: ControlAnswer }
  /** The stable id attributes of Detach audio (written at the call site, where the coverage audit reads them). */
  detachIds: { 'data-cut-action': string }
  onDetach: () => void
  onGain: () => void
  onMute: () => void
  onCleanVoice: () => void
}

/** Linked A/V stays available from its video owner, while an audio clip resolves itself as the exact audio target. The fly-out keeps
 * four audio operations off the first level. For footage whose sound is still inside its file the three sound rows are drawn greyed with
 * ONE reason ("Detach the audio first."), next to Detach audio, which works. */
export function audioEntries(a: AudioEntryArgs): MenuEntry[] {
  if (!a.show) return []
  return [{
    type: 'submenu', label: 'Audio', icon: icon('waveform'), 'data-cut-ctx': 'audio',
    items: [
      a.showDetach && { label: 'Detach audio', icon: icon('waveform'), 'data-cut-ctx': 'detach-audio', ...a.detachIds, title: 'Move this clip’s audio onto its own editable track', onSelect: a.onDetach },
      // The three sound rows are about THIS clip's sound but need it on its own audio clip: ONE reason line for the three (MenuSection), next to Detach audio, which works.
      {
        type: 'section', availability: a.answers.gain,
        items: [
          { label: 'Gain…', icon: icon('mixer'), 'data-cut-ctx': 'gain', 'data-cut-action': 'clip-menu-gain', availability: a.answers.gain, title: 'Open the Audio mixer to change this clip’s level', onSelect: a.onGain },
          { label: 'Mute', icon: icon('mute'), 'data-cut-ctx': 'mute', 'data-cut-action': 'clip-menu-mute', availability: a.answers.mute, title: 'Silence this clip', onSelect: a.onMute },
          { label: 'Clean voice / EQ', icon: icon('waveform'), 'data-cut-ctx': 'clean-voice', 'data-cut-action': 'clip-menu-clean-voice', availability: a.answers.cleanVoice, title: 'Clean voice with noise reduction, gating, compression, and EQ', onSelect: a.onCleanVoice },
        ],
      },
    ],
  }]
}

export interface SourceEntryArgs {
  allowsSourceEdits: boolean
  showMatchFrame: boolean
  /** Reveal Source File needs the desktop app: not drawn in the browser build. */
  showRevealFile: boolean
  /** Fit to fill is not drawn when no gap is beside the clip. */
  showFit: boolean
  /** Nest selection is not drawn unless two or more clips are selected. */
  showNest: boolean
  nestCount: number
  fitDurationMs: number | null
  sourceAssets: Array<[string, Asset]>
  assetPick: AssetPickMode | null
  setAssetPick: Dispatch<SetStateAction<AssetPickMode | null>>
  answers: {
    matchFrame: ControlAnswer; revealProject: ControlAnswer; revealLibrary: ControlAnswer; revealFile: ControlAnswer
    replace: ControlAnswer; fit: ControlAnswer; nest: ControlAnswer
  }
  matchFrame: SourceFrameMatch | null
  /** Stable id attributes written at the call site (the coverage audit reads them there): Match Frame, and the replace and fit choices. */
  ids: { matchFrame: { 'data-cut-action': string; availability: ControlAnswer }; replaceAsset: Record<string, string>; fitAsset: Record<string, string> }
  itemId: string
  onMatchFrame: () => void
  onRevealInProject: () => void
  onRevealInLibrary: () => void
  onRevealSourceFile: () => void
  onReplace: (itemId: string, assetId: string) => void
  onFit: (itemId: string, assetId: string) => void | Promise<void>
  onNest: () => void | Promise<void>
}

const assetIcon = (asset: Asset) => icon(assetMediaKind(asset) === 'audio' ? 'audioClip' : assetMediaKind(asset) === 'image' ? 'image' : 'film')
const seconds = (ms: number) => `${(ms / 1000).toFixed(ms >= 10_000 ? 0 : 1)} s`

/** One "pick a source" row: an inline list of the project's other media. With nothing to pick the row is a plain greyed item
 * (a group without entries would not be drawn at all, and the person must see why). */
function pickEntry(
  a: SourceEntryArgs, mode: AssetPickMode, label: string, iconName: Parameters<typeof Icon>[0]['name'],
  entry: { 'data-cut-ctx': string; 'data-cut-action': string; availability: ControlAnswer }, run: (assetId: string) => void,
): MenuEntry {
  if (a.sourceAssets.length === 0) return { label, icon: icon(iconName), ...entry }
  return {
    type: 'group', label, icon: icon(iconName), ...entry,
    open: a.assetPick === mode, onOpenChange: (open: boolean) => a.setAssetPick(open ? mode : null),
    items: a.sourceAssets.map(([id, asset]): MenuEntry => ({
      label: assetBasename(asset), icon: assetIcon(asset), ...Object.fromEntries(Object.keys(mode === 'replace' ? a.ids.replaceAsset : a.ids.fitAsset).map((attribute) => [attribute, id])),
      title: mode === 'fit' && a.fitDurationMs ? `Fit ${assetBasename(asset)} into the ${seconds(a.fitDurationMs)} gap` : undefined,
      onSelect: () => run(id),
    })),
  }
}

/** Source replacement stays isolated from editorial/media tools so generated overlays cannot accidentally regain a footage-source operation. */
export function sourceEntries(a: SourceEntryArgs): MenuEntry[] {
  if (!a.allowsSourceEdits) return []
  return [{
    type: 'submenu', label: 'Source', icon: icon('film'), 'data-cut-ctx': 'source',
    items: [
      a.showMatchFrame && {
        label: 'Match Frame', icon: icon('screenPlay'), 'data-cut-action': 'match-frame', 'data-cut-ctx': 'match-frame', // the id is also named at the call site (a.ids.matchFrame) where the coverage audit reads it

        title: 'Open the exact source frame under the playhead', availability: a.answers.matchFrame, onSelect: a.onMatchFrame,
      },
      { label: 'Reveal in Project', icon: icon('projectOpen'), 'data-cut-action': 'reveal-source-project', 'data-cut-ctx': 'reveal-source-project', title: 'Reveal this exact registered asset in Project Assets', availability: a.answers.revealProject, onSelect: a.onRevealInProject },
      { label: 'Reveal in Library', icon: icon('folder'), 'data-cut-action': 'reveal-source-library', 'data-cut-ctx': 'reveal-source-library', title: 'Reveal this exact registered asset in the cross-project Library', availability: a.answers.revealLibrary, onSelect: a.onRevealInLibrary },
      a.showRevealFile && { label: 'Reveal Source File', icon: icon('file'), 'data-cut-action': 'reveal-source-file', 'data-cut-ctx': 'reveal-source-file', title: 'Reveal this registered local source file in the desktop file manager', availability: a.answers.revealFile, onSelect: a.onRevealSourceFile },
      { type: 'separator' },
      pickEntry(a, 'replace', 'Replace with…', 'import', { 'data-cut-ctx': 'replace', 'data-cut-action': 'clip-menu-replace', availability: a.answers.replace }, (id) => a.onReplace(a.itemId, id)),
      a.showFit && pickEntry(a, 'fit', 'Fit to fill gap…', 'fitTimeline', { 'data-cut-ctx': 'fit-to-fill', 'data-cut-action': 'clip-menu-fit-to-fill', availability: a.answers.fit }, (id) => { void a.onFit(a.itemId, id) }),
      a.showNest && {
        label: `Nest selection (${a.nestCount})`, icon: icon('layers'), 'data-cut-ctx': 'nest', 'data-cut-action': 'clip-menu-nest', availability: a.answers.nest,
        title: `Collapse the ${a.nestCount} selected clips into one nested clip`, onSelect: () => { void a.onNest() },
      },
    ],
  }]
}
