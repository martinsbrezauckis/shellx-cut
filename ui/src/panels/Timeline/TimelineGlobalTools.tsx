import { useMemo, useRef, useState } from 'react'
import { callVerb, type CutError, type Project, type VerbResult } from '../../lib/client'
import { humanFailureMessage, publishUserActionMessage } from '../../lib/userActionFeedback'
import { assetBasename, assetMediaKind } from './ClipContextMenuModel'
import { mediaContentClass } from './layout'
import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import type { MenuEntry } from '../../ds/overlays'
import { useControl, type ControlAnswer } from '../../lib/availability'
import { noTranscriptKind, noTranscriptSentence } from '../../lib/noTranscript'

type ToolAction = 'trim_edges' | 'split_scenes' | 'mark_scenes'

type ToolDefinition = Pick<GlobalTool, 'id' | 'control' | 'label' | 'title'>

const TOOL_ACTIONS: ToolDefinition[] = [
  {
    id: 'trim_edges',
    control: 'trim-edges',
    label: 'Trim silent start and end',
    title: 'Trim silent start and end from the top and tail of the timeline',
  },
  {
    id: 'split_scenes',
    control: 'split-scenes',
    label: 'Split scenes',
    title: 'Split clips from the first timeline video at detected scene cuts',
  },
  {
    id: 'mark_scenes',
    control: 'mark-scenes',
    label: 'Mark scenes',
    title: 'Mark detected scene cuts from the first timeline video',
  },
]

// Both verbs map every occurrence of one source on one track. Use track order,
// then clip order, and pass the track even when the base video track is empty.
function firstSceneTarget(project: Project | null) {
  if (!project) return
  for (const track of project.tracks ?? []) {
    if (track.kind !== 'video') continue
    for (const clip of track.clips) {
      if (!('asset' in clip) || mediaContentClass(track, clip) !== 'video') continue
      const asset = project.assets?.[clip.asset]
      if (!asset || asset.portable_overlay || assetMediaKind(asset) !== 'video') continue
      return { args: { asset: clip.asset, track: track.id }, name: assetBasename(asset), locked: !!track.locked }
    }
  }
}

function resultNumber(result: unknown, key: string): number {
  if (!result || typeof result !== 'object') return 0
  const value = (result as Record<string, unknown>)[key]
  return typeof value === 'number' && Number.isFinite(value) ? value : 0
}

type ToolFeedback = { message: string; tone?: 'success' | 'info'; code?: string }

function toolResultMessage({ id, label }: ToolDefinition, r: VerbResult<unknown>): ToolFeedback {
  if (!r.ok) {
    if (id !== 'trim_edges' && r.error?.code === 'not_found' && r.error.suggested_action?.includes('media.perception')) {
      return { message: `${label}: scene analysis is missing. Wait for the video to finish importing and try again.`, code: r.error.code }
    }
    const kind = id === 'trim_edges' && noTranscriptKind(r.error)
    const reason = kind ? noTranscriptSentence(kind) : humanFailureMessage(r.error, 'The edit failed')
    return { message: `${label}: ${reason}`, code: r.error?.code }
  }
  if (id === 'split_scenes') {
    const splits = resultNumber(r.result, 'splits')
    if (splits > 0) return { message: `Split scenes: ${splits} split${splits === 1 ? '' : 's'}`, tone: 'success' }
    const message = resultNumber(r.result, 'scene_cuts') > 0
      ? 'Split scenes: no new splits. Cuts must be at least half a second apart and away from clip edges.'
      : 'Split scenes: no scene cuts found'
    return { message, tone: 'info' }
  }
  if (id === 'mark_scenes') {
    const markers = resultNumber(r.result, 'markers_added')
    const added = `${markers} marker${markers === 1 ? '' : 's'} added`
    const errors = (r.result as { errors?: CutError[] } | undefined)?.errors
    if (errors?.length) {
      const reason = humanFailureMessage(errors[0], 'Could not add a marker')
      return { message: `Mark scenes: ${added}, ${errors.length} failed. ${reason}`, code: errors[0].code }
    }
    if (markers > 0) return { message: `Mark scenes: ${added}`, tone: 'success' }
    const message = resultNumber(r.result, 'scene_cuts') > 0
      ? 'Mark scenes: no scene cuts in the clips on this track'
      : 'Mark scenes: no scene cuts found'
    return { message, tone: 'info' }
  }
  const trimmed = resultNumber(r.result, 'leading_trimmed_ms') + resultNumber(r.result, 'trailing_trimmed_ms')
  return { message: trimmed > 0 ? `Trim silent start and end: trimmed ${trimmed}ms` : 'Trim silent start and end: nothing trimmed' }
}

export interface GlobalTool {
  id: ToolAction
  /** The stable `data-cut-action` of the control. */
  control: string
  label: string
  title: string
  icon: 'rippleDelete' | 'marker'
  answer: ControlAnswer
  /** This tool's own run is going: shown as busy by the control, not as a grey. */
  running: boolean
  run: () => void
}

/** The three scene and silence tools with their answers, shared by the menu entries and the
 * plain buttons. A tool that needs a video is greyed while the project has none; while one
 * tool runs the other two wait (the running one shows its own busy state). */
function useGlobalTools(project: Project | null, menu = false) {
  const target = useMemo(() => firstSceneTarget(project), [project])
  const hasMedia = useMemo(() => Object.keys(project?.assets ?? {}).length > 0, [project])
  const [busy, setBusy] = useState<ToolAction | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const noteTimer = useRef<ReturnType<typeof setTimeout> | null>(null)

  const flash = (message: string) => {
    setNote(message)
    if (noteTimer.current) clearTimeout(noteTimer.current)
    noteTimer.current = setTimeout(() => setNote(null), 3500)
  }

  const conditions = (id: ToolAction) => ({
    'project.none': !project,
    'operation.running': busy !== null && busy !== id,
    // Trimming the silent ends needs no video, only media: the common sentence. The scene tools need a video.
    'project.no-media': id === 'trim_edges' && !hasMedia,
    'timeline.no-video': id !== 'trim_edges' && !target,
    'track.locked': id === 'split_scenes' && !!target?.locked,
  })
  const answers = {
    trim_edges: useControl('trim-edges', conditions('trim_edges')),
    split_scenes: useControl('split-scenes', conditions('split_scenes')),
    mark_scenes: useControl('mark-scenes', conditions('mark_scenes')),
  }
  const runTool = async (tool: ToolDefinition) => {
    const { id, label } = tool
    if (busy || answers[id].state !== 'ready') return
    const sceneVerb = id === 'split_scenes' ? 'edit.split_at_scenes' : 'edit.mark_scenes'
    const report = ({ message, ...detail }: ToolFeedback) => {
      // The menu closes on selection. Show the outcome without requiring a second visit.
      if (menu && id !== 'trim_edges') publishUserActionMessage(message, { source: sceneVerb, ...detail })
      else flash(message)
    }
    setBusy(id)
    try {
      if (id === 'trim_edges') report(toolResultMessage(tool, await callVerb('edit.trim_edges', {})))
      else if (target) report(toolResultMessage(tool, await callVerb(sceneVerb, target.args)))
    } catch {
      report({ message: `${label}: server unreachable. Try again.` })
    } finally {
      setBusy(null)
    }
  }

  const tools: GlobalTool[] = TOOL_ACTIONS.map((tool) => ({
    ...tool,
    label: tool.id !== 'trim_edges' && target ? `${tool.label} · ${target.name}` : tool.label,
    title: tool.id !== 'trim_edges' && target ? `${tool.title} (${target.name} on ${target.args.track})` : tool.title,
    icon: tool.id === 'trim_edges' ? 'rippleDelete' : 'marker',
    answer: answers[tool.id],
    running: busy === tool.id,
    run: () => void runTool(tool),
  }))
  return { tools, note }
}

/** The three tools as entries of a shared Menu (the Automate menu's way once it moves onto the
 * shared Menu), with the outcome note to draw after them. */
export function useGlobalToolItems(project: Project | null): { items: MenuEntry[]; note: string | null } {
  const { tools, note } = useGlobalTools(project, true)
  const items: MenuEntry[] = tools.map((tool) => ({
    label: tool.running ? 'Working...' : tool.label,
    icon: <Icon name={tool.icon} size={14} />,
    title: tool.title,
    'data-cut-action': tool.control,
    'data-cut-tool': tool.id,
    availability: tool.answer,
    onSelect: tool.run,
  }))
  return { items, note }
}

export default function TimelineGlobalTools({ project }: { project: Project | null }) {
  const { tools, note } = useGlobalTools(project)
  const [trim, split, mark] = tools
  return (
    <span className="tl-global-tools" data-cut-timeline-tools>
      <Button variant="quiet" size="sm" role="menuitem" icon={<Icon name={trim.icon} size={14} />} data-cut-action="trim-edges" data-cut-tool="trim_edges" tooltip={trim.title} availability={trim.answer} busy={trim.running} onClick={trim.run}>
        {trim.running ? 'Working...' : trim.label}
      </Button>
      <Button variant="quiet" size="sm" role="menuitem" icon={<Icon name={split.icon} size={14} />} data-cut-action="split-scenes" data-cut-tool="split_scenes" tooltip={split.title} availability={split.answer} busy={split.running} onClick={split.run}>
        {split.running ? 'Working...' : split.label}
      </Button>
      <Button variant="quiet" size="sm" role="menuitem" icon={<Icon name={mark.icon} size={14} />} data-cut-action="mark-scenes" data-cut-tool="mark_scenes" tooltip={mark.title} availability={mark.answer} busy={mark.running} onClick={mark.run}>
        {mark.running ? 'Working...' : mark.label}
      </Button>
      {note && <span className="tl-save-note" data-cut-timeline-tools-note>{note}</span>}
    </span>
  )
}
