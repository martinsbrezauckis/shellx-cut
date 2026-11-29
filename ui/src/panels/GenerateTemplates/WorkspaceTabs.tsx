import { Tabs } from '../../ds/controls'
import type { GenerateWorkspaceTab } from './model'

interface WorkspaceTabsProps {
  tab: GenerateWorkspaceTab
  onTab: (tab: GenerateWorkspaceTab) => void
}

const TABS: Array<{ id: GenerateWorkspaceTab; label: string }> = [
  { id: 'templates', label: 'Templates' },
  { id: 'prompt', label: 'Prompt' },
  { id: 'storyboard', label: 'Storyboard' },
  { id: 'media', label: 'AI media' },
]

export default function WorkspaceTabs({ tab, onTab }: WorkspaceTabsProps) {
  return (
    <Tabs
      label="Generate workspace"
      variant="underline"
      className="gt-tabs"
      value={tab}
      onChange={(value) => onTab(TABS.find((item) => item.id === value)?.id ?? tab)}
      tabs={TABS.map((item) => ({ value: item.id, label: item.label, props: { 'data-cut-generate-tab': item.id } }))}
    />
  )
}
