// Environment/index.tsx — the start wizard + Settings>Environment surface.
// Role: two presentations of the SAME EnvCards grid:
//   • StartWizard — a first-run MODAL that surfaces when the doctor reports a
//     missing/degraded ESSENTIAL (ffmpeg). Dismissible ("continue without"),
//     never blocks the editor for non-essentials. Family modal chrome.
//   • EnvironmentPanel — a settings DRAWER reachable any time from the status-
//     bar environment chip, rendering the same cards.
// Both are RELAY-DRIVABLE per public contract invariant 1 + the 100%-surface rule: an
// agent opens them with ui.open{panel:"wizard"|"environment"} (App.tsx routes
// the ui_command), and their open/closed state is reported in ui.state. The
// download action goes through system.fetch_tool (handled inside EnvCards).
// Callers: App.tsx. Deps: EnvCards, lib/doctor, environment.css.

import { useCallback, useEffect, useState } from 'react'
import type { DoctorReport } from '../../lib/doctor'
import { openCutManual } from '../../lib/manual'
import { Button } from '../../ds/controls'
import { Dialog, Drawer } from '../../ds/overlays'
import EnvCards from './EnvCards'
import SettingsCategoryContent from './SettingsCategoryContent'
import SettingsShell from './SettingsShell'
import { settingsCategory, type SettingsCategoryId } from './settingsModel'
import './environment.css'

interface CommonProps {
  report: DoctorReport | null
  /** Re-fetch the doctor (after a fetch action / manual refresh). */
  onRefresh: () => Promise<DoctorReport | null>
  /** Close this surface. */
  onClose: () => void
}

interface EnvironmentPanelProps extends CommonProps {
  onOpenRecording?: () => void
  onOpenAssets?: () => void
  assetPaths?: Readonly<Record<string, string>>
  hasProject?: boolean
  projectSession?: number
  initialCategory?: SettingsCategoryId
  onCategoryChange?: (category: SettingsCategoryId) => void
}

function SetupPath({ essentialMissing }: { essentialMissing: boolean }) {
  return (
    <section className="env-setup-path" data-cut-setup-path>
      <div className="env-setup-step" data-cut-setup-step="ffmpeg">
        <span className={`env-setup-num${essentialMissing ? ' env-setup-num--missing' : ''}`}>1</span>
        <div>
          <strong>Video processing</strong>
          <span>Install the required video tools so preview, import, and export work.</span>
        </div>
      </div>
      <div className="env-setup-step" data-cut-setup-step="media">
        <span className="env-setup-num">2</span>
        <div>
          <strong>Add media</strong>
          <span>Import a clip, then drag it to the base timeline or add it at the playhead.</span>
        </div>
      </div>
      <div className="env-setup-step" data-cut-setup-step="agent">
        <span className="env-setup-num">3</span>
        <div>
          <strong>Optional agent</strong>
          <span>For Chat, sign in to Claude Code, Codex, Grok or Antigravity outside Cut. Generate options vary by provider.</span>
        </div>
      </div>
      <Button
        className="env-setup-manual"

        data-cut-setup-manual
        tooltip="Open the setup guide in the bundled manual"
        onClick={() => openCutManual('cut.preview.ffmpeg_setup')}
      >
        Setup guide
      </Button>
    </section>
  )
}

// ---------------------------------------------------------------------------
// Start wizard (first-run modal)
// ---------------------------------------------------------------------------

/** First-run wizard. Shown when an essential dep is missing. Dismissible. */
export function StartWizard({ report, onRefresh, onClose }: CommonProps) {
  if (!report) return null
  const essentialMissing = !report.essential_ok

  return (
    <Dialog
      size="lg"
      title="Welcome to ShellX Cut"
      description={essentialMissing
        ? 'One essential tool is missing. Install it to start editing — the rest is optional.'
        : 'Your environment is ready. Here is what ShellX Cut found.'}
      className="env-modal"
      data-cut-wizard
      data-cut-wizard-open="true"
      data-cut-env-scanned-at={report.scanned_at}
      data-cut-wizard-essential-ok={report.essential_ok}
      scrimProps={{ 'data-cut-wizard-scrim': '' }}
      closeProps={{ 'data-cut-wizard-close': '' }}
      onClose={() => onClose()}
      footer={(
        <>
          <Button data-cut-wizard-refresh tooltip="Check this machine again" onClick={() => void onRefresh()}>
            Check again
          </Button>
          {/* never blocks the editor: non-essentials are skippable */}
          <Button variant="primary" data-cut-wizard-dismiss onClick={onClose}>
            {essentialMissing ? 'Continue without' : 'Start editing'}
          </Button>
        </>
      )}
    >
      <SetupPath essentialMissing={essentialMissing} />
      <EnvCards report={report} onChanged={onRefresh} groups={['tools']} showMeta={false} />
    </Dialog>
  )
}

// ---------------------------------------------------------------------------
// Environment panel (settings drawer)
// ---------------------------------------------------------------------------

/** Settings>Environment drawer — the same cards, reachable any time. */
export function EnvironmentPanel({
  report,
  onRefresh,
  onClose,
  onOpenRecording = onClose,
  onOpenAssets = onClose,
  assetPaths = {},
  hasProject = false,
  projectSession = 0,
  initialCategory = 'overview',
  onCategoryChange,
}: EnvironmentPanelProps) {
  const [active, setActive] = useState<SettingsCategoryId>(initialCategory)
  const [query, setQuery] = useState('')
  // A scan that answers with nothing is a failed read (known, not guessed):
  // the pages say so with a Re-scan step instead of "Checking..." forever.
  const [scanFailed, setScanFailed] = useState(false)
  const [scanning, setScanning] = useState(false)
  const rescan = useCallback(async () => {
    setScanning(true)
    try {
      const next = await onRefresh()
      setScanFailed(next === null)
      return next
    } catch {
      setScanFailed(true)
      return null
    } finally {
      setScanning(false)
    }
  }, [onRefresh])
  // ui.open can navigate between Settings destinations while this drawer is
  // already mounted. Keep the internal category synchronized with that route.
  useEffect(() => setActive(initialCategory), [initialCategory])
  const navigateCategory = (category: SettingsCategoryId) => {
    setActive(category)
    onCategoryChange?.(category)
  }

  return (
    <Drawer
      size="split"
      title="Settings"
      description={settingsCategory(active).description}
      className="env-settings-shell settings-drawer"
      data-cut-environment
      data-cut-environment-open="true"
      data-cut-env-scanned-at={report?.scanned_at}
      scrimProps={{ 'data-cut-environment-scrim': '' }}
      closeProps={{ 'data-cut-environment-close': '' }}
      onClose={() => onClose()}
      headerActions={(
        <Button data-cut-environment-refresh busy={scanning} tooltip="Check tools and services again" onClick={() => void rescan()}>
          {scanning ? 'Checking…' : active === 'video-performance' ? 'Check again' : 'Re-scan'}
        </Button>
      )}
    >
      <SettingsShell active={active} onActive={navigateCategory} query={query} onQuery={setQuery}>
        <SettingsCategoryContent
          active={active}
          report={report}
          scanFailed={scanFailed && !report}
          onRefresh={rescan}
          onNavigate={navigateCategory}
          onOpenRecording={onOpenRecording}
          onOpenAssets={onOpenAssets}
          assetPaths={assetPaths}
          hasProject={hasProject}
          projectSession={projectSession}
        />
      </SettingsShell>
    </Drawer>
  )
}
