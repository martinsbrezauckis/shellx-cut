import type { ReactNode } from 'react'
import ThemeToggle from '../../components/ThemeToggle'
import { FIXED_KEY_ACTIONS, displayBinding } from '../../lib/keymap'
import type { DoctorReport } from '../../lib/doctor'
import { Button, Kbd } from '../../ds/controls'
import { Card, Disclosure, FactList } from '../../ds/containers'
import { EmptyState, Notice } from '../../ds/feedback'
import { AvailabilityGroup } from '../../lib/availability'
import { machineCheckConditions } from './settingsConditions'
import About from './About'
import AgentControl from './AgentControl'
import EnvCards, { type EnvCardGroup } from './EnvCards'
import ExportDestination from './ExportDestination'
import KeymapEditor from './KeymapEditor'
import HealthRecovery from './HealthRecovery'
import MotionManagement from './MotionManagement'
import SettingsOverview from './SettingsOverview'
import UpdateNetworkSettings from './UpdateNetworkSettings'
import type { SettingsCategoryId } from './settingsModel'
import './settings-sections.css'

interface SettingsCategoryContentProps {
  active: SettingsCategoryId
  report: DoctorReport | null
  /** The last machine check answered with nothing. */
  scanFailed?: boolean
  onRefresh: () => Promise<DoctorReport | null>
  onNavigate: (category: SettingsCategoryId) => void
  onOpenRecording: () => void
  assetPaths: Readonly<Record<string, string>>
  hasProject: boolean
  projectSession: number
  onOpenAssets: () => void
}

function Section({
  id,
  eyebrow,
  title,
  description,
  children,
}: {
  id: SettingsCategoryId
  eyebrow: string
  title: string
  description: string
  children: ReactNode
}) {
  return (
    <section className="settings-section" aria-labelledby={`settings-${id}-title`} data-cut-settings-section={id}>
      <div className="settings-section-head">
        <p className="settings-eyebrow">{eyebrow}</p>
        <h3 id={`settings-${id}-title`}>{title}</h3>
        <p>{description}</p>
      </div>
      {children}
    </section>
  )
}

function CardGroups({
  report,
  scanFailed = false,
  onRefresh,
  groups,
}: {
  report: DoctorReport | null
  scanFailed?: boolean
  onRefresh: () => Promise<DoctorReport | null>
  groups: readonly EnvCardGroup[]
}) {
  return report ? (
    <EnvCards report={report} onChanged={onRefresh} groups={groups} showMeta={false} />
  ) : scanFailed ? (
    <EmptyState
      variant="error"
      text="The machine check did not finish."
      data-cut-env-scan-failed
      action={<Button data-cut-action="settings-scan-retry" data-cut-settings-scan-retry data-cut-env-scan-retry onClick={() => void onRefresh()}>{groups.includes('tools') ? 'Check again' : 'Re-scan'}</Button>}
    />
  ) : (
    <div className="env-empty" data-cut-env-checking>
      <AvailabilityGroup id="settings-machine-check" conditions={machineCheckConditions({ loading: true })} blocked="replace" />
    </div>
  )
}

export default function SettingsCategoryContent({
  active,
  report,
  scanFailed = false,
  onRefresh,
  onNavigate,
  onOpenRecording,
  assetPaths,
  hasProject,
  projectSession,
  onOpenAssets,
}: SettingsCategoryContentProps) {
  switch (active) {
    case 'overview':
      return <SettingsOverview report={report} scanFailed={scanFailed} onNavigate={onNavigate} onOpenRecording={onOpenRecording} onRescan={() => void onRefresh()} />
    case 'health-recovery':
      return <HealthRecovery assetPaths={assetPaths} hasProject={hasProject} projectSession={projectSession} onRefreshDoctor={onRefresh} onOpenAssets={onOpenAssets} onOpenRecording={onOpenRecording} onOpenToolchain={() => onNavigate('video-performance')} />
    case 'general':
      return (
        <Section id={active} eyebrow="Basics" title="General" description="Choose where finished work goes and how the interface looks.">
          <ExportDestination />
          <section className="env-appearance"><ThemeToggle variant="row" /></section>
        </Section>
      )
    case 'editing':
      return (
        <Section id={active} eyebrow="Editor" title="Editing" description="Customize editor keys without changing fixed app or recording controls.">
          <KeymapEditor />
        </Section>
      )
    case 'video-performance':
      return (
        <Section id={active} eyebrow="Local tools" title="Video & performance" description="Check the tools that power import, preview and export on this machine.">
          <CardGroups report={report} scanFailed={scanFailed} onRefresh={onRefresh} groups={['tools']} />
          <MotionManagement />
        </Section>
      )
    case 'ai-transcription':
      return (
        <Section id={active} eyebrow="Optional local AI" title="AI & transcription" description="Set up speech analysis, captions and background removal only when you need them.">
          <CardGroups report={report} scanFailed={scanFailed} onRefresh={onRefresh} groups={['perception', 'matte']} />
        </Section>
      )
    case 'recording': {
      const recordingKeys = FIXED_KEY_ACTIONS.filter((action) => action.group === 'recording')
      return (
        <Section id={active} eyebrow="Capture" title="Recording" description="Permissions and sources are checked live inside the Record workspace.">
          <Card
            as="article"
            className="settings-callout"
            data-cut-settings-recording-callout
            title="Run the live readiness check"
            actions={(
              <Button variant="cut" className="settings-callout-action" data-cut-settings-open-recording onClick={onOpenRecording}>
                Open Record workspace
              </Button>
            )}
          >
            <p>Open Record to verify screens, windows, microphone and system-audio support on this machine.</p>
          </Card>
          <Disclosure
            variant="details"
            title={`Fixed recording shortcuts (${recordingKeys.length})`}
            className="settings-advanced"
            data-cut-settings-recording-keys-toggle
            containerProps={{ 'data-cut-settings-recording-keys': '' }}
          >
            <FactList items={recordingKeys.map((action) => ({ key: action.id, label: action.label, value: <Kbd keys={displayBinding(action.binding)} /> }))} />
          </Disclosure>
        </Section>
      )
    }
    case 'services-integrations':
      return (
        <Section id={active} eyebrow="Optional connections" title="Services & integrations" description="Connect only the external speech and review tools your workflow uses.">
          <CardGroups report={report} scanFailed={scanFailed} onRefresh={onRefresh} groups={['services', 'judges']} />
        </Section>
      )
    case 'agent-control':
      return (
        <Section id={active} eyebrow="Local control" title="Agent control" description="Connect an assistant to work with your open project. Use a local MCP client or the Debug API without a second authority layer.">
          <AgentControl report={report} />
        </Section>
      )
    case 'storage-privacy':
      return (
        <Section id={active} eyebrow="Local-first" title="Storage & privacy" description="Understand what stays local before enabling optional external workflows.">
          <Notice tone="info" form="panel" className="settings-privacy-note" title="Projects and edit history stay on this machine.">
            Media leaves the machine only when you deliberately use an external generation, dubbing, review, or agent workflow.
          </Notice>
          <UpdateNetworkSettings />
          <CardGroups report={report} scanFailed={scanFailed} onRefresh={onRefresh} groups={['disk']} />
        </Section>
      )
    case 'about':
      return (
        <Section id={active} eyebrow="Application" title="About ShellX Cut" description="Version, update policy and project links.">
          <About report={report} />
          {report && (
            <div className="env-meta" data-cut-env-meta>
              {report.os}/{report.arch} · scanned {new Date(report.scanned_at).toLocaleTimeString()}
            </div>
          )}
        </Section>
      )
  }
}
