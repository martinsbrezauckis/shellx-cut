import { useMemo, useRef, useState } from 'react'
import { callVerb, type Project, type VerbResult } from '../../lib/client'
import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import type { MenuEntry } from '../../ds/overlays'
import { useControl, type ControlAnswer } from '../../lib/availability'
import { noTranscriptKind, noTranscriptSentence } from '../../lib/noTranscript'

type ToolAction = 'trim_edges' | 'split_scenes' | 'mark_scenes'

const TOOL_ACTIONS: { id: ToolAction; control: string; label: string; title: string }[] = [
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
    title: 'Split the first imported video at detected scene cuts',
  },
  {
    id: 'mark_scenes',
    control: 'mark-scenes',
    label: 'Mark scenes',
    title: 'Add timeline markers at detected scene cuts',
  },
]

function resultNumber(result: unknown, key: string): number {
  if (!result || typeof result !== 'object') return 0
  const value = (result as Record<string, unknown>)[key]
  return typeof value === 'number' && Number.isFinite(value) ? value : 0
}

function toolResultMessage(id: ToolAction, r: VerbResult<unknown>): string {
  if (!r.ok) return noTranscriptKind(r.error) ? `Trim silent start and end: ${noTranscriptSentence(noTranscriptKind(r.error)!)}` : `${id}: ${r.error?.message ?? r.error?.code ?? 'failed'}`
  if (id === 'split_scenes') {
    const splits = resultNumber(r.result, 'splits')
    const sceneCuts = resultNumber(r.result, 'scene_cuts')
    if (splits > 0) return `Split at scenes: ${splits} split${splits === 1 ? '' : 's'}`
    if (sceneCuts > 0) return 'Split at scenes: scene cuts were outside the current clip'
    return 'Split at scenes: no scene cuts found'
  }
  if (id === 'mark_scenes') {
    const markers = resultNumber(r.result, 'markers_added')
    const sceneCuts = resultNumber(r.result, 'scene_cuts')
    if (markers > 0) return `Mark scenes: ${markers} marker${markers === 1 ? '' : 's'} added`
    if (sceneCuts > 0) return 'Mark scenes: scene cuts were outside the current clip'
    return 'Mark scenes: no scene cuts found'
  }
  const trimmed = resultNumber(r.result, 'leading_trimmed_ms') + resultNumber(r.result, 'trailing_trimmed_ms')
  return trimmed > 0 ? `Trim silent start and end: trimmed ${trimmed}ms` : 'Trim silent start and end: nothing trimmed'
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
function useGlobalTools(project: Project | null) {
  const firstAsset = useMemo(() => (project ? Object.keys(project.assets ?? {})[0] : undefined), [project])
  const [busy, setBusy] = useState<ToolAction | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const noteTimer = useRef<ReturnType<typeof setTimeout> | null>(null)

  const flash = (message: string) => {
    setNote(message)
    if (noteTimer.current) clearTimeout(noteTimer.current)
    noteTimer.current = setTimeout(() => setNote(null), 3500)
  }

  const runTool = async (id: ToolAction) => {
    setBusy(id)
    try {
      let r: VerbResult<unknown>
      if (id === 'trim_edges') r = await callVerb('edit.trim_edges', {})
      else if (!firstAsset) {
        flash('No asset imported')
        return
      } else if (id === 'split_scenes') r = await callVerb('edit.split_at_scenes', { asset: firstAsset })
      else r = await callVerb('edit.mark_scenes', { asset: firstAsset })
      flash(toolResultMessage(id, r))
    } catch {
      flash(`${id}: server unreachable`)
    } finally {
      setBusy(null)
    }
  }

  const conditions = (id: ToolAction) => ({
    'project.none': !project,
    'operation.running': busy !== null && busy !== id,
    // Trimming the silent ends needs no video, only media: the common sentence. The scene tools need a video.
    'project.no-media': id === 'trim_edges' && !firstAsset,
    'timeline.no-video': id !== 'trim_edges' && !firstAsset,
  })
  const answers = {
    trim_edges: useControl('trim-edges', conditions('trim_edges')),
    split_scenes: useControl('split-scenes', conditions('split_scenes')),
    mark_scenes: useControl('mark-scenes', conditions('mark_scenes')),
  }
  const tools: GlobalTool[] = TOOL_ACTIONS.map((tool) => ({
    ...tool,
    icon: tool.id === 'trim_edges' ? 'rippleDelete' : 'marker',
    answer: answers[tool.id],
    running: busy === tool.id,
    run: () => void runTool(tool.id),
  }))
  return { tools, note }
}

/** The three tools as entries of a shared Menu (the Automate menu's way once it moves onto the
 * shared Menu), with the outcome note to draw after them. */
export function useGlobalToolItems(project: Project | null): { items: MenuEntry[]; note: string | null } {
  const { tools, note } = useGlobalTools(project)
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
