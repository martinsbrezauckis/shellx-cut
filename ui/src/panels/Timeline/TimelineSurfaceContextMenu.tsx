import { ContextMenu } from '../../ds/overlays'
import { Icon } from '../../icons'
import type { Project } from '../../lib/client'
import { useAvailability } from '../../lib/availability'
import { useControl } from '../../lib/availability/Greying'
import { runUserVerb } from '../../lib/userActionFeedback'
import type { LaidItem } from './layout'
import { gapFitRule, pasteRule, rangeInRule, rangeOutRule } from './clipMenuFacts'
import { gapFillState, type TimelineSurfaceMenuState } from './TimelineSurfaceMenuModel'

interface TimelineSurfaceContextMenuProps {
  menu: Extract<TimelineSurfaceMenuState, { kind: 'empty' | 'gap' }>
  project: Project | null
  allItems: LaidItem[]
  clipboardClipId: string | null
  clipboardKind: 'video' | 'audio' | null
  durationMs: number
  onSeek: (atMs: number) => void
  onExportRange: (range: [number, number] | null) => void
  onAddTrack: (kind: 'video' | 'audio') => void | Promise<void>
  onPasteAt: (atMs: number, trackId: string) => void
  /** Bring media in (the empty timeline's button). Absent: the row is not drawn. */
  onImport?: () => void
  onClose: () => void
}

const icon = (name: Parameters<typeof Icon>[0]['name']) => <Icon name={name} size={14} />

/** Rule id or null as the conditions of one control (a true entry greys it). */
const when = (rule: string | null): Record<string, boolean> => (rule ? { [rule]: true } : {})

/** Empty-lane and gap menus. A menu FOR an empty place: only what makes sense there (GREYING.md P3, form i).
 * Clip menus remain in their own owner; the locked-track menu is the track menu. */
export default function TimelineSurfaceContextMenu(props: TimelineSurfaceContextMenuProps) {
  if (props.menu.kind === 'empty') return <EmptyLaneMenu {...props} menu={props.menu} />
  if (props.menu.kind === 'gap') return <GapMenu {...props} menu={props.menu} />
  return null
}

function EmptyLaneMenu({
  menu, project, clipboardClipId, clipboardKind, durationMs, onSeek, onExportRange, onAddTrack, onPasteAt, onImport, onClose,
}: TimelineSurfaceContextMenuProps & { menu: Extract<TimelineSurfaceMenuState, { kind: 'empty' }> }) {
  const track = menu.trackId ? project?.tracks.find((candidate) => candidate.id === menu.trackId) ?? null : null
  const desktop = useAvailability('shell.desktop')
  const noMedia = !!project && Object.keys(project.assets ?? {}).length === 0
  const atMs = Math.round(menu.atMs)
  // Hooks run for every row; a row that is not drawn passes no condition, so the agent never sees a control that is not on screen.
  const paste = useControl('timeline-menu-empty-paste', track ? when(pasteRule(track, !!clipboardClipId, clipboardKind)) : {})
  const markIn = useControl('timeline-menu-mark-in', when(rangeInRule(menu.atMs, durationMs)))
  const markOut = useControl('timeline-menu-mark-out', when(rangeOutRule(menu.atMs)))
  return <ContextMenu
    at={{ x: menu.x, y: menu.y }}
    label="Timeline menu"
    items={[
    !!project && noMedia && !!onImport && desktop.state !== 'absent' && {
      label: 'Import media…', icon: icon('import'), 'data-cut-timeline-ctx': 'empty-import', 'data-cut-action': 'timeline-menu-import',
      onSelect: () => onImport?.(),
    },
    { label: 'Seek here', icon: icon('marker'), 'data-cut-timeline-ctx': 'empty-seek', onSelect: () => onSeek(menu.atMs) },
    !!track && {
      label: 'Paste copied clip here', icon: icon('paste'), 'data-cut-timeline-ctx': 'empty-paste', 'data-cut-action': 'timeline-menu-empty-paste', availability: paste,
      onSelect: () => onPasteAt(menu.atMs, track.id),
    },
    !!project && {
      label: 'Add marker here', icon: icon('marker'), 'data-cut-timeline-ctx': 'empty-marker',
      onSelect: () => { void runUserVerb('edit.add_marker', { at_ms: atMs, label: `m @ ${atMs}ms`, rationale: 'add marker from empty timeline menu' }, 'Could not add a marker.') },
    },
    !!project && {
      label: 'Set export in', icon: icon('marker'), 'data-cut-timeline-ctx': 'empty-mark-in', 'data-cut-action': 'timeline-menu-mark-in', availability: markIn,
      onSelect: () => onExportRange([atMs, Math.round(durationMs)]),
    },
    !!project && {
      label: 'Set export out', icon: icon('marker'), 'data-cut-timeline-ctx': 'empty-mark-out', 'data-cut-action': 'timeline-menu-mark-out', availability: markOut,
      onSelect: () => onExportRange([0, atMs]),
    },
    { type: 'separator' },
    !!project && { label: 'Add video track', icon: icon('video'), 'data-cut-timeline-ctx': 'empty-add-video-track', onSelect: () => { void onAddTrack('video') } },
    !!project && { label: 'Add audio track', icon: icon('audioClip'), 'data-cut-timeline-ctx': 'empty-add-audio-track', onSelect: () => { void onAddTrack('audio') } },
  ]}
    onClose={() => onClose()}
    data-cut-timeline-empty-menu=""
    data-cut-timeline-context-kind="empty"
    data-cut-timeline-context-track={track?.id ?? ''}
    data-cut-timeline-context-at-ms={String(atMs)}
  />
}

function GapMenu({
  menu, project, allItems, clipboardClipId, clipboardKind, onSeek, onExportRange, onPasteAt, onClose,
}: TimelineSurfaceContextMenuProps & { menu: Extract<TimelineSurfaceMenuState, { kind: 'gap' }> }) {
  const gap = allItems.find((candidate) => candidate.id === menu.itemId && candidate.kind === 'gap') ?? null
  const track = gap ? project?.tracks.find((candidate) => candidate.id === gap.trackId) ?? null : null
  const source = clipboardClipId ? allItems.find((candidate) => candidate.id === clipboardClipId) ?? null : null
  const fitRule = gap && track ? gapFitRule(gapFillState(gap, track, source), clipboardKind) : null
  const paste = useControl('timeline-menu-gap-paste', track ? when(pasteRule(track, !!clipboardClipId, clipboardKind)) : {})
  const fit = useControl('timeline-menu-gap-fit', when(fitRule))
  if (!gap || !track) return null
  return <ContextMenu
    at={{ x: menu.x, y: menu.y }}
    label={`Gap menu, ${Math.round(gap.durMs)} ms`}
    items={[
    { label: 'Seek to gap start', icon: icon('marker'), 'data-cut-timeline-ctx': 'gap-seek', onSelect: () => onSeek(gap.startMs) },
    {
      label: 'Paste copied clip here', icon: icon('paste'), 'data-cut-timeline-ctx': 'gap-paste', 'data-cut-action': 'timeline-menu-gap-paste', availability: paste,
      onSelect: () => onPasteAt(gap.startMs, track.id),
    },
    {
      label: 'Select gap range', icon: icon('fitTimeline'), 'data-cut-timeline-ctx': 'gap-select-range',
      onSelect: () => onExportRange([Math.round(gap.startMs), Math.round(gap.startMs + gap.durMs)]),
    },
    {
      label: 'Fit copied clip to gap', icon: icon('fitTimeline'), 'data-cut-timeline-ctx': 'gap-fit-clipboard', 'data-cut-action': 'timeline-menu-gap-fit', availability: fit,
      onSelect: () => {
        if (!source) return
        void runUserVerb('edit.fit_to_fill', { track: gap.trackId, at_ms: Math.round(gap.editorialStartMs), source_clip: source.id, rationale: `fit copied ${source.id} into gap on ${gap.trackId}` }, 'Could not fit the copied clip into this gap.')
      },
    },
  ]}
    onClose={() => onClose()}
    data-cut-gap-menu=""
    data-cut-timeline-context-kind="gap"
    data-cut-timeline-context-track={track.id}
    data-cut-timeline-context-at-ms={String(Math.round(gap.editorialStartMs))}
  />
}
