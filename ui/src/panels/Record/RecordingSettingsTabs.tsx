import { useAvailability } from '../../lib/availability'
import { useId, useState, type ReactNode } from 'react'
import { panelIdOf, TabPanel, Tabs } from '../../ds/controls'

export type RecordingSettingsSection = 'camera' | 'background' | 'timer' | 'timing' | 'quality'

const SECTIONS: readonly { id: RecordingSettingsSection; label: string }[] = [
  { id: 'camera', label: 'Camera' },
  { id: 'background', label: 'Background' },
  { id: 'timer', label: 'Video timer' },
  { id: 'timing', label: 'Start, length & pause' },
  { id: 'quality', label: 'Video quality' },
]

interface RecordingSettingsTabsProps {
  pages: Record<RecordingSettingsSection, ReactNode>
}

/** Keep every page mounted so draft inputs survive a tab switch. */
export function RecordingSettingsTabs({ pages }: RecordingSettingsTabsProps) {
  const pause = useAvailability('record.pause')
  const [active, setActive] = useState<RecordingSettingsSection>('camera')
  const id = useId()
  return (
    <div className="rec-settings-tabs">
      <Tabs
        label="Recording option sections"
        variant="vertical"
        idBase={id}
        value={active}
        onChange={(value) => setActive(value as RecordingSettingsSection)}
        tabs={SECTIONS.map((section) => ({
          value: section.id,
          label: section.id === 'timing' && pause.state === 'absent' ? 'Start & length' : section.label,
          panelId: panelIdOf(id, section.id),
          props: { 'data-cut-rec-settings-tab': section.id },
        }))}
      />
      {SECTIONS.map((section) => (
        <TabPanel
          key={section.id}
          className="rec-settings-tabs__panel"
          idBase={id}
          value={section.id}
          selected={active === section.id}
          tabIndex={0}
          data-cut-rec-settings-panel={section.id}
        >{pages[section.id]}</TabPanel>
      ))}
    </div>
  )
}
