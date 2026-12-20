import { useEffect, useMemo, useState } from 'react'
import { useAvailability, useControl, type AvailabilitySubject } from '../../lib/availability'
import { publishUserActionHint } from '../../lib/userActionFeedback'
import { Button, IconButton, Toolbar, ToolbarSeparator } from '../../ds/controls'
import { Menu } from '../../ds/overlays'
import type { TimeDisplayMode, LaidItem } from './layout'
import { BASE_PPS, formatClock, MAX_ZOOM, ZOOM_KEY_FACTOR } from './layout'
import { TIME_DISPLAY_LABEL, TIME_DISPLAY_TITLE } from '../../lib/timedisplay'
import { Icon } from '../../icons'
import SpeedControl, { SpeedCustomField } from './SpeedControl'
import { useOverflowFit, type OverflowItem } from './TimelineToolbarOverflow'
import TimelineSaveActions, { TimelineGifAction, useSaveRangeAnswer } from './TimelineSaveActions'
import TimelineAutomationMenu, { useAutomationMenuItems } from './TimelineAutomationMenu'
import { useGlobalToolItems } from './TimelineGlobalTools'
import type { Project } from '../../lib/client'
import { displayBinding, getBinding } from '../../lib/keymap'

interface TimelineToolbarProps {
  playheadMs: number
  project: Project | null
  fps: number
  timeMode: TimeDisplayMode
  zoom: number
  razorMode: boolean
  /** Trim tool: select (normal) | slip | slide | roll — `t` cycles. */
  trimTool: 'select' | 'slip' | 'slide' | 'roll'
  snapEnabled: boolean
  selectedClipCount: number
  selectedMedia: LaidItem[]
  selectionSpeed: number | undefined
  hasBeatMarkers: boolean
  canMulticam: boolean
  syncNote: string | null
  savingRange: boolean
  savingGif: boolean
  saveNote: string | null
  canAskAgent: boolean
  /** The smallest zoom the timeline allows (it fits the whole timeline): at it, Zoom - is greyed. Unknown: never greyed. */
  minZoom?: number
  /** Non-empty only when EVERY selected clip is on a locked track; the first id is the track [Unlock track] opens. */
  lockedSelectionTrackIds?: readonly string[]
  onCycleTimeDisplay: () => void
  onZoom: (nextZoom: number, anchorMs: number) => void
  onToggleRazor: () => void
  onCycleTrimTool: () => void
  onToggleSnap: () => void
  onAddTrack: (kind: 'video' | 'audio') => void | Promise<void>
  onRippleTrim: (side: 'start' | 'end') => void | Promise<void>
  onDeleteSelection: (ripple: boolean) => void
  onSetSpeed: (factor: number, expectedClipIds?: readonly string[]) => void
  onSyncByAudio: () => void | Promise<void>
  onMulticamSwitch: () => void | Promise<void>
  onCutToBeat: () => void | Promise<void>
  onSaveRange: () => void
  onSaveGif: () => void
  onAskAgent: () => void
}

export default function TimelineToolbar({
  playheadMs,
  project,
  fps,
  timeMode,
  zoom,
  razorMode,
  trimTool,
  snapEnabled,
  selectedClipCount,
  selectedMedia,
  selectionSpeed,
  hasBeatMarkers,
  canMulticam,
  syncNote,
  savingRange,
  savingGif,
  saveNote,
  canAskAgent,
  minZoom,
  lockedSelectionTrackIds,
  onCycleTimeDisplay,
  onZoom,
  onToggleRazor,
  onCycleTrimTool,
  onToggleSnap,
  onAddTrack,
  onRippleTrim,
  onDeleteSelection,
  onSetSpeed,
  onSyncByAudio,
  onMulticamSwitch,
  onCutToBeat,
  onSaveRange,
  onSaveGif,
  onAskAgent,
}: TimelineToolbarProps) {
  const [, refreshKeymap] = useState(0)
  useEffect(() => {
    const refresh = () => refreshKeymap((count) => count + 1)
    document.addEventListener('cut:keymap-changed', refresh)
    return () => document.removeEventListener('cut:keymap-changed', refresh)
  }, [])
  const razorKey = getBinding('timeline.razor')
  const splitKey = getBinding('timeline.split')
  const trimKey = getBinding('timeline.trimTool')
  const snapKey = getBinding('timeline.snap')
  const razorTip = <span className="ds-tip__lines">
    <span className="ds-tip__line">Click a clip to split where you click.{razorKey && <kbd className="ds-tip__key">{displayBinding(razorKey)}</kbd>}</span>
    <span className="ds-tip__line">Split at playhead{splitKey && <kbd className="ds-tip__key">{displayBinding(splitKey)}</kbd>}</span>
  </span>
  const hasSelectedVideo = selectedMedia.some((i) => i.kind === 'video')
  const subject: AvailabilitySubject = {
    selectedKinds: [...selectedMedia.flatMap(item => item.kind === 'gap' ? [] : [item.contentClass === 'gap' ? item.kind : item.contentClass ?? item.kind]),
      ...Array.from({ length: Math.max(0, selectedClipCount - selectedMedia.length) }, () => 'caption' as const)],
  }
  // Hidden by the KIND of the selection (0.6.120): these never apply to what is held.
  const speedHidden = useAvailability('editing.speed', subject).state === 'absent'
  const pictureHidden = useAvailability('editing.picture-tools', subject).state === 'absent'
  const gifHidden = useAvailability('editing.gif', subject).state === 'absent'

  const selectionHasRamp = useMemo(() => {
    const ids = new Set(selectedMedia.map((item) => item.id))
    return !!project?.tracks.some((track) => track.clips.some((clip) => 'id' in clip && ids.has(clip.id) && !!(clip as { speed_ramp?: unknown }).speed_ramp))
  }, [project, selectedMedia])
  const noSelection = selectedClipCount === 0
  const noMedia = selectedMedia.length === 0
  const speedTargetIds = selectedMedia.map((item) => item.id).sort()
  const speedTargetKey = JSON.stringify(speedTargetIds)
  const deleteConditions = { 'selection.no-clip': noSelection, 'track.locked': (lockedSelectionTrackIds?.length ?? 0) > 0 }

  const zoomOut = useControl('zoom-out', { 'timeline.zoom-out-limit': minZoom !== undefined && zoom <= minZoom + 1e-9 })
  const zoomIn = useControl('zoom-in', { 'timeline.zoom-in-limit': zoom >= MAX_ZOOM })
  const rippleDel = useControl('ripple-del', deleteConditions)
  const liftDel = useControl('lift-del', deleteConditions)
  const speed = useControl('timeline-speed', { 'selection.no-clip': noMedia, 'clip.speed-ramp': selectionHasRamp, 'track.locked': (lockedSelectionTrackIds?.length ?? 0) > 0 })
  const gif = useControl('save-gif', { 'selection.no-video-clip': !hasSelectedVideo })
  const save = useSaveRangeAnswer(noMedia)

  // One call serves the Automate button and the Automate sub-menu of More (a second call would register every control twice).
  const automation = useAutomationMenuItems({ project, selectedMediaCount: selectedMedia.length, hasBeatMarkers, canMulticam, onSyncByAudio, onMulticamSwitch, onCutToBeat, tools: useGlobalToolItems(project) })

  const zoomLabel = `${zoom >= 1 ? zoom.toFixed(1) : zoom.toFixed(2)}\u00d7`
  const openGrade = () => document.dispatchEvent(new CustomEvent('cut:open-grade'))
  const openLayer = () => document.dispatchEvent(new CustomEvent('cut:open-layer'))
  const openMatte = () => document.dispatchEvent(new CustomEvent('cut:open-matte'))
  const TITLE = {
    grade: 'Adjust contrast, brightness, saturation, white balance, and looks',
    layer: 'Position, scale, crop, and reorder the selected overlay',
    matte: 'Cut the subject out of the selected clip without a green screen',
  }
  // Ask agent stays usable while the project identity loads (under a second): the refusal after the click says why.
  const askAgent = () => {
    if (!canAskAgent) { publishUserActionHint('Wait for the project to finish loading.'); return }
    onAskAgent()
  }

  const items: OverflowItem[] = [
    {
      key: 'add-video-track', sig: '', group: 0,
      bar: <Button variant="quiet" size="sm" icon={<Icon name="video" size={14} />} data-cut-action="add-video-track" tooltip="Add a video track for another angle, overlay, or picture-in-picture layer" onClick={() => void onAddTrack('video')}>Video track</Button>,
    },
    {
      key: 'add-audio-track', sig: '', group: 0,
      bar: <Button variant="quiet" size="sm" icon={<Icon name="waveform" size={14} />} data-cut-action="add-audio-track" tooltip="Add an audio track for dialogue, music, ambience, or effects" onClick={() => void onAddTrack('audio')}>Audio track</Button>,
    },
    {
      key: 'ripple-trim-start', sig: '', group: 1,
      bar: <Button variant="quiet" size="sm" icon={<Icon name="skipBack" size={14} />} data-cut-action="ripple-trim-start" tooltip="Ripple trim the active clip start to the playhead" shortcut="Q" onClick={() => void onRippleTrim('start')}>Trim start</Button>,
    },
    {
      key: 'ripple-trim-end', sig: '', group: 1,
      bar: <Button variant="quiet" size="sm" icon={<Icon name="skipForward" size={14} />} data-cut-action="ripple-trim-end" tooltip="Ripple trim the active clip end to the playhead" shortcut="W" onClick={() => void onRippleTrim('end')}>Trim end</Button>,
    },
    {
      key: 'ripple-del', sig: '', group: 1,
      bar: <Button variant="quiet" size="sm" icon={<Icon name="rippleDelete" size={14} />} data-cut-action="ripple-del" data-cut-tool="ripple-del" tooltip="Remove the selection and close the gap" shortcut="Del" availability={rippleDel} onClick={() => onDeleteSelection(true)}>Ripple del</Button>,
    },
    {
      key: 'lift-del', sig: '', group: 1,
      bar: <Button variant="quiet" size="sm" icon={<Icon name="liftDelete" size={14} />} data-cut-action="lift-del" data-cut-tool="lift-del" tooltip="Remove the selection and leave a gap of equal length" shortcut="Alt+Del" availability={liftDel} onClick={() => onDeleteSelection(false)}>Lift del</Button>,
    },
    ...(speedHidden ? [] : [{
      key: 'speed', sig: `speed:${selectionSpeed ?? ''}`, group: 2,
      bar: <SpeedControl key={speedTargetKey} data-cut-action="timeline-speed" availability={speed} current={selectionSpeed} expectedClipIds={speedTargetIds} onSet={onSetSpeed} />,
    }]),
    ...(pictureHidden ? [] : [
      {
        key: 'color', sig: '', group: 2,
        bar: <Button variant="quiet" size="sm" data-cut-action="open-grade" tooltip={TITLE.grade} onClick={openGrade}>Color</Button>,
      },
      {
        key: 'transform', sig: '', group: 2,
        bar: <Button variant="quiet" size="sm" data-cut-action="open-layer" tooltip={TITLE.layer} onClick={openLayer}>Transform</Button>,
      },
      {
        key: 'matte', sig: '', group: 2,
        bar: <Button variant="quiet" size="sm" data-cut-action="open-matte" tooltip={TITLE.matte} onClick={openMatte}>Remove background</Button>,
      },
    ]),
    ...(gifHidden ? [] : [{
      key: 'gif', sig: `gif:${savingGif}`, group: 3,
      bar: <span data-cut-action="timeline-gif" className="tl-contents"><TimelineGifAction data-cut-action="save-gif" availability={gif} savingGif={savingGif} onSaveGif={onSaveGif} /></span>,
    }]),
    {
      key: 'ask-agent', sig: '', group: 3, right: true,
      bar: <Button variant="quiet" size="sm" icon={<Icon name="agent" size={14} />} data-cut-action="timeline-ask-agent" tooltip="Open Agent Chat with this selected timeline target" onClick={askAgent}>Ask agent</Button>,
    },
    {
      key: 'save', sig: `save:${savingRange}:${saveNote ?? ''}`, group: 3,
      bar: <TimelineSaveActions availability={save} savingRange={savingRange} saveNote={saveNote} onSaveRange={onSaveRange} />,
    },
    {
      key: 'automate', sig: '', group: 4,
      bar: <TimelineAutomationMenu automation={automation} onSyncByAudio={onSyncByAudio} onMulticamSwitch={onMulticamSwitch} onCutToBeat={onCutToBeat} />,
    },
  ]
  const { strip, shown } = useOverflowFit(items)

  // With no project every control of the strip would be greyed for one reason: the strip is not
  // drawn and the timeline shows the one sentence and its starting action instead.
  if (!project) return null
  const visible = items.slice(0, shown)
  const hiddenItems = items.slice(shown)
  const gone = (key: string) => hiddenItems.some((item) => item.key === key)
  return (
    <div className="tl-toolbar" data-cut-timeline-toolbar data-cut-action="timeline-toolbar">
      <Button
        variant="secondary"
        size="sm"
        className="tl-tc-chip"
        data-cut-tc-readout
        data-cut-time-display={timeMode}
        tooltip={TIME_DISPLAY_TITLE[timeMode]}
        onClick={onCycleTimeDisplay}
      >
        {formatClock(playheadMs, fps, timeMode)}
        <span className="tl-tc-mode" data-cut-time-mode={timeMode}>{TIME_DISPLAY_LABEL[timeMode]}</span>
      </Button>
      <div className="tl-zoom-chip">
        <IconButton size="xs" label="Zoom out" tooltip={`Show more time on the timeline. At 1×, one second spans ${BASE_PPS} pixels.`} shortcut="-" glyph="&minus;" data-cut-zoom-out="" data-cut-action="zoom-out" availability={zoomOut} onClick={() => onZoom(zoom / ZOOM_KEY_FACTOR, playheadMs)} />
        <span data-cut-zoom-readout>Zoom {zoomLabel}</span>
        <IconButton size="xs" label="Zoom in" tooltip={`Show more detail on the timeline. At 1×, one second spans ${BASE_PPS} pixels.`} shortcut="+" glyph="+" data-cut-zoom-in="" data-cut-action="zoom-in" availability={zoomIn} onClick={() => onZoom(zoom * ZOOM_KEY_FACTOR, playheadMs)} />
      </div>

      <Toolbar label="Timeline tools" className="tl-tools" data-cut-tools="" ref={strip}>
        <span className="tl-item" data-tl-always="">
          <Button
            variant="quiet" size="sm" icon={<Icon name="razor" size={14} />} pressed={razorMode}
            data-cut-tool="razor" data-cut-on={razorMode || undefined}
            tooltip={razorTip} aria-keyshortcuts={razorKey || undefined}
            onClick={onToggleRazor}
          >Razor</Button>
          <Button
            variant="quiet" size="sm" icon={<Icon name="sliders" size={14} />} pressed={trimTool !== 'select'}
            data-cut-tool="trim" data-cut-trim-tool={trimTool}
            tooltip="Slip shifts the source, slide moves a clip between neighbors, and roll moves a shared cut. Esc returns to Select." shortcut={trimKey ? displayBinding(trimKey) : undefined} aria-keyshortcuts={trimKey || undefined}
            onClick={onCycleTrimTool}
          >{trimTool === 'select' ? 'Trim' : `Trim: ${trimTool}`}</Button>
          <Button
            variant="quiet" size="sm" icon={<Icon name="snap" size={14} />} pressed={snapEnabled}
            data-cut-tool="snap" data-cut-on={snapEnabled || undefined}
            tooltip="Snap to clip edges, markers, playhead. Hold Shift to bypass per move." shortcut={snapKey ? displayBinding(snapKey) : undefined} aria-keyshortcuts={snapKey || undefined}
            onClick={onToggleSnap}
          >Snap</Button>
        </span>
        {visible.map((item, index) => (
          <span
            key={item.key}
            className={`tl-item${item.right ? ' tl-item--right' : ''}`}
            data-tl-item={item.key}
          >
            {(index === 0 || visible[index - 1].group !== item.group) && <ToolbarSeparator />}
            {item.bar}
          </span>
        ))}
        {hiddenItems.length > 0 && (
          <span className="tl-more" data-tl-more="">
            <Menu
              label="More timeline tools"
              size="sm"
              align="end"
              data-cut-more-menu=""
              trigger={<IconButton size="xs" label="More" tooltip="More timeline tools" icon={<Icon name="moreH" size={14} />} data-cut-action="timeline-more" />}
              items={[
                { label: 'Video track', icon: <Icon name="video" size={14} />, 'data-cut-action': 'add-video-track', hidden: !gone('add-video-track'), onSelect: () => void onAddTrack('video') },
                { label: 'Audio track', icon: <Icon name="waveform" size={14} />, 'data-cut-action': 'add-audio-track', hidden: !gone('add-audio-track'), onSelect: () => void onAddTrack('audio') },
                { type: 'separator' },
                { label: 'Trim start', icon: <Icon name="skipBack" size={14} />, shortcut: 'Q', 'data-cut-action': 'ripple-trim-start', hidden: !gone('ripple-trim-start'), onSelect: () => void onRippleTrim('start') },
                { label: 'Trim end', icon: <Icon name="skipForward" size={14} />, shortcut: 'W', 'data-cut-action': 'ripple-trim-end', hidden: !gone('ripple-trim-end'), onSelect: () => void onRippleTrim('end') },
                { label: 'Ripple del', icon: <Icon name="rippleDelete" size={14} />, shortcut: 'Del', 'data-cut-action': 'ripple-del', 'data-cut-tool': 'ripple-del', hidden: !gone('ripple-del'), availability: rippleDel, onSelect: () => onDeleteSelection(true) },
                { label: 'Lift del', icon: <Icon name="liftDelete" size={14} />, shortcut: 'Alt+Del', 'data-cut-action': 'lift-del', 'data-cut-tool': 'lift-del', hidden: !gone('lift-del'), availability: liftDel, onSelect: () => onDeleteSelection(false) },
                { type: 'separator' },
                {
                  type: 'group', label: 'Speed', icon: <Icon name="speed" size={14} />, availability: speed, 'data-cut-action': 'timeline-speed', hidden: speedHidden || !gone('speed'),
                  items: [
                    { label: '0.5×', radio: true, checked: selectionSpeed === 0.5, 'data-cut-action': 'speed-preset', 'data-cut-speed-preset': 0.5, onSelect: () => onSetSpeed(0.5, speedTargetIds) },
                    { label: '1×', radio: true, checked: selectionSpeed === 1, 'data-cut-action': 'speed-preset', 'data-cut-speed-preset': 1, onSelect: () => onSetSpeed(1, speedTargetIds) },
                    { label: '2×', radio: true, checked: selectionSpeed === 2, 'data-cut-action': 'speed-preset', 'data-cut-speed-preset': 2, onSelect: () => onSetSpeed(2, speedTargetIds) },
                    { type: 'row', label: 'Custom speed', render: () => <SpeedCustomField key={speedTargetKey} current={selectionSpeed} availability={speed} onSet={(factor) => onSetSpeed(factor, speedTargetIds)} /> },
                  ],
                },
                { label: 'Color', title: TITLE.grade, 'data-cut-action': 'open-grade', hidden: pictureHidden || !gone('color'), onSelect: openGrade },
                { label: 'Transform', title: TITLE.layer, 'data-cut-action': 'open-layer', hidden: pictureHidden || !gone('transform'), onSelect: openLayer },
                { label: 'Remove background', title: TITLE.matte, 'data-cut-action': 'open-matte', hidden: pictureHidden || !gone('matte'), onSelect: openMatte },
                { type: 'separator' },
                { label: savingGif ? 'GIF…' : 'GIF', title: 'Export the selected video clips as a looping GIF, up to 30 seconds', 'data-cut-action': 'save-gif', hidden: gifHidden || !gone('gif'), availability: gif, onSelect: onSaveGif },
                { label: 'Ask agent', icon: <Icon name="agent" size={14} />, title: 'Open Agent Chat with this selected timeline target', 'data-cut-action': 'timeline-ask-agent', hidden: !gone('ask-agent'), onSelect: askAgent },
                { label: savingRange ? 'Saving…' : 'Save to Assets', title: 'Render the selected timeline span as a reusable asset', 'data-cut-action': 'save-range', hidden: !gone('save'), availability: save, onSelect: onSaveRange },
                { type: 'group', label: 'Automate', icon: <Icon name="autopilot" size={14} />, availability: automation.trigger, 'data-cut-action': 'timeline-automate', hidden: !gone('automate'), items: automation.items },
              ]}
            />
          </span>
        )}
      </Toolbar>
      {syncNote && (
        <span className="tl-action-note" data-cut-timeline-action-note role="status">
          {syncNote}
        </span>
      )}
    </div>
  )
}
