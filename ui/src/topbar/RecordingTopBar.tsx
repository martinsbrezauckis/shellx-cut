import ThemeToggle from '../components/ThemeToggle'
import { envHealthLevel, type DoctorReport } from '../lib/doctor'
import type { Project } from '../lib/client'
import { BrandMark, Icon } from '../icons'
import type { WorkspaceMode } from '../layout/useLayout'
import { WorkspaceModeTabs } from './WorkspaceModeTabs'
import SequenceSwitcher from './SequenceSwitcher'
import { Button } from '../ds/controls/index'
import { AvailabilityGroup, groupReasonId } from '../lib/availability'
import type { RecordingWorkspaceAdmissionPhase } from '../panels/Record/recordingWorkspaceAdmission'

interface RecordingTopBarProps {
  project: Project | null
  onProjectChanged?: () => void
  onSequenceChanged?: () => void
  doctor: DoctorReport | null
  manualOpen: boolean
  onMode: (mode: WorkspaceMode) => void
  backDisabled?: boolean
  /** Which moment of the capture holds the page. The app shell passes it; until it does, the phase is read from the old reason text. */
  backPhase?: RecordingWorkspaceAdmissionPhase
  /** Legacy: the finished sentence. Only used to find the phase when `backPhase` is absent; never drawn. */
  backReason?: string | null
  onOpenSetup: () => void
  onOpenManual: () => void
}


/** The phase named by the shell's older reason text (kept until the shell passes `backPhase`). */
function phaseFromReason(reason: string | null | undefined): RecordingWorkspaceAdmissionPhase {
  const text = (reason ?? '').toLowerCase()
  if (text.includes('countdown')) return 'countdown'
  if (text.startsWith('starting')) return 'starting'
  if (text.startsWith('finishing')) return 'finalizing'
  if (text.startsWith('check')) return 'recovery'
  return 'recording'
}

/** Focused chrome for Recording Studio. Editing and export tools deliberately
 * stay out of this mode because they cannot affect an active capture. */
export default function RecordingTopBar({
  project,
  onProjectChanged,
  onSequenceChanged,
  doctor,
  manualOpen,
  onMode,
  backDisabled = false,
  backPhase,
  backReason = null,
  onOpenSetup,
  onOpenManual,
}: RecordingTopBarProps) {
  const health = envHealthLevel(doctor)
  // One condition, one sentence: the same rule greys the Sequence menu and the Edit tab, and its sentence is the bar's one visible line.
  const phase = backDisabled ? (backPhase ?? phaseFromReason(backReason)) : 'idle'
  const exit = {
    'record.exit-countdown': phase === 'countdown',
    'record.exit-starting': phase === 'starting',
    'record.exit-recording': phase === 'recording',
    'record.exit-finalizing': phase === 'finalizing',
    'record.exit-recovery': phase === 'recovery',
  }

  return (
    <header
      className="tb tb--recording"
      data-panel="topbar"
      data-cut-panel="topbar"
      data-cut-recording-chrome
    >
      <div className="tb-brand">
        <BrandMark />
        <span className="tb-title">
          <span className="tb-wordmark">ShellX CUT</span>
          <span className="tb-proj" data-cut-project>
            · {project ? `${project.name}.cutproj` : 'new recording'}
          </span>
        </span>
      </div>

      {/* One group: the Sequence menu and the Edit tab grey together while a capture owns the page, and the
          group's one visible line (drawn at the right by CSS order) says what to do for that moment. */}
      <AvailabilityGroup id="record-exit" conditions={exit} blocked="grey" reasonClassName="tb-recording-back-reason">
        {project && (
          <SequenceSwitcher
            project={project}
            onProjectChanged={onProjectChanged}
            onSequenceChanged={onSequenceChanged}
          />
        )}

        <WorkspaceModeTabs mode="record" onMode={onMode} exitReasonId={groupReasonId('record-exit')} />
      </AvailabilityGroup>

      <span className="tb-spacer" />

      <Button
        className="tb-nav"
        icon={<Icon name="settings" size={16} tone="brand" />}
        data-cut-setup-btn
        data-cut-settings-btn
        data-cut-setup-health={health}
        aria-label="Recording settings"
        tooltip="Recording destinations, permissions, and tools"
        onClick={onOpenSetup}
      >
        <span className="tb-nav-label">Settings</span>
      </Button>
      <Button
        className="tb-nav"
        icon={<Icon name="manual" size={16} tone="brand" />}
        data-cut-manual-link
        aria-label="Recording manual"
        pressed={manualOpen}
        tooltip={manualOpen ? 'Close the bundled manual' : 'Open the Recording Studio manual'}
        onClick={onOpenManual}
      >
        <span className="tb-nav-label">Manual</span>
      </Button>
      <ThemeToggle variant="icon" />
    </header>
  )
}
