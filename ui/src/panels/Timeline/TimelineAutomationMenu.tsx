import { Button } from '../../ds/controls'
import { Menu, type MenuEntry } from '../../ds/overlays'
import { Icon } from '../../icons'
import type { Project } from '../../lib/client'
import type { ControlAnswer } from '../../lib/availability'
import { useControl } from '../../lib/availability/Greying'
import { conditionsOf } from './clipMenuFacts'
import { greyAnswer } from '../../lib/availability'

export interface AutomationMenuArgs {
  project: Project | null
  selectedMediaCount: number
  hasBeatMarkers: boolean
  canMulticam: boolean
  onSyncByAudio: () => void | Promise<void>
  onMulticamSwitch: () => void | Promise<void>
  onCutToBeat: () => void | Promise<void>
  /** Ignored: the toolbar's own status line shows the note (the copy inside the menu is gone). */
  syncNote?: string | null
  /** The scene and silence tools as entries: wp12a's `useGlobalToolItems(project)`, called once by the toolbar. */
  tools: { items: readonly MenuEntry[]; note: string | null }
}

const icon = (name: Parameters<typeof Icon>[0]['name']) => <Icon name={name} size={14} />

/** The Automate entries as data: the one hook the toolbar calls (once), whether it draws them under the Automate button or
 * nests them as a sub-menu of its More menu. Each row greys with its own short reason; with no media in the project every row
 * shares `project.no-media`, so the shared menu greys the BUTTON once instead of listing them. `open` is false while the menu is
 * closed: a closed menu registers no control for the agent. */
export function useAutomationMenuItems(args: AutomationMenuArgs, open = true): { items: MenuEntry[]; trigger: ControlAnswer; answers: { sync: ControlAnswer; multicam: ControlAnswer; beat: ControlAnswer }; tools: { items: readonly MenuEntry[]; note: string | null } } {
  const { project, selectedMediaCount, hasBeatMarkers, canMulticam, onSyncByAudio, onMulticamSwitch, onCutToBeat } = args
  const noMedia = !!project && Object.keys(project.assets ?? {}).length === 0
  const tools = args.tools
  const first = noMedia ? 'project.no-media' : null
  const trigger = useControl('timeline-automate', conditionsOf(first))
  // While the menu is closed the rows register nothing for the agent: a pure answer stands in (the trigger carries the reason).
  const syncWhen = conditionsOf(first, selectedMediaCount < 2 && 'timeline.sync-needs-two')
  const multicamWhen = conditionsOf(first, !canMulticam && 'timeline.multicam-needs-tracks')
  const beatWhen = conditionsOf(first, !hasBeatMarkers && 'timeline.cut-to-beat-needs-beats')
  const syncLive = useControl('sync-by-audio', open ? syncWhen : {})
  const multicamLive = useControl('multicam-switch', open ? multicamWhen : {})
  const beatLive = useControl('cut-to-beat', open ? beatWhen : {})
  const sync = open ? syncLive : greyAnswer(syncWhen)
  const multicam = open ? multicamLive : greyAnswer(multicamWhen)
  const beat = open ? beatLive : greyAnswer(beatWhen)
  const items: MenuEntry[] = [
    { label: 'Sync by audio', icon: icon('waveform'), 'data-cut-action': 'sync-by-audio', availability: sync, title: 'Align two or more recordings of the same event by matching their audio', onSelect: () => { void onSyncByAudio() } },
    { label: 'Auto multicam', icon: icon('split'), 'data-cut-action': 'multicam-switch', availability: multicam, title: 'Cut a program track to the loudest active speaker across synced camera angles', onSelect: () => { void onMulticamSwitch() } },
    { label: 'Cut to beat', icon: icon('marker'), 'data-cut-action': 'cut-to-beat', availability: beat, title: 'Split the video track on each music beat for a beat-synced montage', onSelect: () => { void onCutToBeat() } },
    { type: 'separator' },
    ...tools.items,
    !!tools.note && { type: 'row', label: 'Result', render: () => <span className="tl-save-note" data-cut-timeline-tools-note>{tools.note}</span> },
  ]
  return { items, trigger, answers: { sync, multicam, beat }, tools }
}

/** What `useAutomationMenuItems` returns: the toolbar calls the hook once and gives the result to the button and to its More menu. */
export type AutomationMenu = ReturnType<typeof useAutomationMenuItems>

/** The Automate button and its menu. The trigger carries the one shared reason.
 * The three entries are written out here (the coverage audit reads `items` as text) and in `useAutomationMenuItems` for the More menu:
 * the two lists are the same rows; a change goes into both. */
export default function TimelineAutomationMenu({ automation, onSyncByAudio, onMulticamSwitch, onCutToBeat }: {
  automation: AutomationMenu
  onSyncByAudio: () => void | Promise<void>
  onMulticamSwitch: () => void | Promise<void>
  onCutToBeat: () => void | Promise<void>
}) {
  const { trigger, answers, tools } = automation
  return (
    <div className="tl-automation" data-cut-timeline-automation>
      <Menu
        label="Automate"
        data-cut-timeline-automation-menu=""
        size="sm"
        side="bottom"
        align="end"
        trigger={
          <Button
            size="sm"
            variant="quiet"
            data-cut-timeline-automation-trigger=""
            data-cut-action="timeline-automate"
            availability={trigger}
            tooltip="Timeline automation: sync, multicam, beat, silence, and scene tools"
            icon={icon('autopilot')}
            iconRight={icon('chevronDown')}
          >
            Automate
          </Button>
        }
        items={[
          { label: 'Sync by audio', icon: icon('waveform'), 'data-cut-action': 'sync-by-audio', availability: answers.sync, title: 'Align two or more recordings of the same event by matching their audio', onSelect: () => { void onSyncByAudio() } },
          { label: 'Auto multicam', icon: icon('split'), 'data-cut-action': 'multicam-switch', availability: answers.multicam, title: 'Cut a program track to the loudest active speaker across synced camera angles', onSelect: () => { void onMulticamSwitch() } },
          { label: 'Cut to beat', icon: icon('marker'), 'data-cut-action': 'cut-to-beat', availability: answers.beat, title: 'Split the video track on each music beat for a beat-synced montage', onSelect: () => { void onCutToBeat() } },
          { type: 'separator' },
          ...tools.items,
          !!tools.note && { type: 'row', label: 'Result', render: () => <span className="tl-save-note" data-cut-timeline-tools-note>{tools.note}</span> },
        ]}
      />
    </div>
  )
}
