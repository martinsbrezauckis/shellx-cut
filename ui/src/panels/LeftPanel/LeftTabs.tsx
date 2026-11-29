import { Icon } from '../../icons'
import { IconButton, Tabs } from '../../ds/controls'
import type { LeftTab } from '../../layout/useLayout'
import './leftpanel.css'

/** The prefix of the tab and pane ids (the panes stay mounted, so each tab names its pane). */
export const TAB_ID_BASE = 'lp'

/** The left panel's tab row: the shared Tabs (a tab that does not fit goes into "More tabs", nothing is cut) and
 * the button that folds the sidebar. */
export function LeftTabs({ tab, onTab, assetCount, onCollapse }: { tab: LeftTab; onTab: (tab: LeftTab) => void; assetCount: number; onCollapse: () => void }) {
  return (
      <div className="lp__tabs">
        <Tabs
          label="Sidebar"
          variant="underline"
          idBase={TAB_ID_BASE}
          value={tab}
          onChange={(value) => onTab(value as LeftTab)}
          tabs={[
            { value: 'projects', label: 'Projects', props: { 'data-cut-left-tab': 'projects', 'data-cut-manual-id': 'cut.top.projects' } },
            { value: 'assets', label: 'Assets', count: assetCount > 0 ? assetCount : undefined, countProps: { 'data-cut-asset-badge': String(assetCount) }, props: { 'data-cut-left-tab': 'assets', 'data-cut-manual-id': 'cut.left.assets' } },
            { value: 'transcript', label: 'Transcript', props: { 'data-cut-left-tab': 'transcript', 'data-cut-manual-id': 'cut.left.transcript' } },
            { value: 'generate', label: 'Generate', props: { 'data-cut-left-tab': 'generate', 'data-cut-manual-id': 'cut.left.generate' } },
            { value: 'find', label: 'Find', props: { 'data-cut-left-tab': 'find', 'data-cut-manual-id': 'cut.left.find' } },
          ]}
        />
        <span className="lp__tabs-spacer" />
        <IconButton
          size="sm"
          label="Collapse sidebar"
          icon={<Icon name="collapseLeft" size={14} />}
          data-cut-action="collapse-left"
          onClick={onCollapse}
        />
      </div>
  )
}
