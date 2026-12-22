// panels/LeftPanel — the tabbed left sidebar (Projects | Assets | Transcript | Generate | Find).
// Role: hosts the left-rail surfaces under a tab strip so they SHARE the
// sidebar width instead of competing for it (transcript + assets remain
// tabs in the left sidebar"). Both panes stay MOUNTED and are toggled with
// display:none — switching tabs never loses transcript scroll/search/reel state
// or the Assets selection. The Assets tab carries a live count badge so imports
// arriving while the user is on the Transcript tab are visible immediately.
// The strip also owns the sidebar COLLAPSE button (left half of the "collapse
// both side panels" request; the right rail's lives in Review's header).
// Callers: App.tsx. Dependencies: Transcript, Assets panels + lib/client types.

import { useEffect } from 'react'
import type { OpRecord, Project, Transcript as TranscriptData } from '../../lib/client'
import type { DoctorReport } from '../../lib/doctor'
import type { LeftTab, FindSurface } from '../../layout/useLayout'
import type { SourceNavigationState } from '../../app/useSourceNavigationController'
import Transcript from '../Transcript'
import Assets from '../Assets'
import GenerateTemplatesWorkspace, { type GenerateWorkspaceTab } from '../GenerateTemplates'
import ProjectsPanel from '../Projects'
import StockDrawer from '../Stock'
import type { StockImportCoordinator } from '../Stock/importCoordinator'
import SearchDrawer from '../Search'
import type { useMediaIntelligence } from '../Search/useMediaIntelligence'
import SequenceIndex from '../SequenceIndex'
import { Icon } from '../../icons'
import { panelIdOf, Tabs } from '../../ds/controls'
import { LeftTabs, TAB_ID_BASE } from './LeftTabs'
import './leftpanel.css'

export interface LeftPanelProps {
  project: Project | null
  projectScope: number
  searchSession: ReturnType<typeof useMediaIntelligence>
  doctor: DoctorReport | null
  /** App-owned complete durable history; shared with Review and Transcript. */
  ops: OpRecord[]
  playheadMs: number
  transcripts: Record<string, TranscriptData>
  /** The currently-selected clip (Timeline) — drives the Transcript SELECTED-CLIP view. */
  selectedClipId: string | null
  onCutWords: (asset: string, wordRange: [number, number], rationale?: string) => void
  onRestore: (opId: string) => void
  onSeek?: (atMs: number) => void
  /** Active tab (persisted in layout). */
  tab: LeftTab
  onTab: (t: LeftTab) => void
  /** Which Find surface the Find tab shows, + its setter. */
  findSurface: FindSurface
  onFindSurface: (s: FindSurface) => void
  /** Which native Generate sub-surface is visible. */
  generateTab: GenerateWorkspaceTab
  onGenerateTab: (tab: GenerateWorkspaceTab) => void
  /** Hard-reset + reload after a project reopen/create (App.onProjectSwitched). */
  onReopenProject: () => void
  /** Refresh after a child surface mutates project state (App.resync). */
  onProjectChanged: () => void
  onSequenceChanged: () => void | Promise<void>
  /** Collapse the whole sidebar (App hides it, shows the expand strip). */
  onCollapse: () => void
  /** App-routed exact registered asset requested by a timeline/source occurrence. */
  sourceNavigation?: SourceNavigationState | null
  /** App-owned so a Find sub-surface remount cannot bypass an active import. */
  stockImportCoordinator: StockImportCoordinator
}

export default function LeftPanel({
  project,
  projectScope,
  searchSession,
  doctor,
  ops,
  playheadMs,
  transcripts,
  selectedClipId,
  onCutWords,
  onRestore,
  onSeek,
  tab,
  onTab,
  findSurface,
  onFindSurface,
  generateTab,
  onGenerateTab,
  onReopenProject,
  onProjectChanged,
  onSequenceChanged,
  onCollapse,
  sourceNavigation,
  stockImportCoordinator,
}: LeftPanelProps) {
  const assetCount = Object.keys(project?.assets ?? {}).length
  const paneClass = (name: LeftTab) => `lp__pane${tab === name ? '' : ' lp__pane--hidden'}`

  // Find Moment and Sequence Index both open media through the shared Source
  // Monitor event. Assets stays mounted so it can receive the payload; reveal
  // its tab as part of the same event so the resulting monitor is not hidden
  // behind the Find pane.
  useEffect(() => {
    const revealSourceMonitor = () => onTab('assets')
    document.addEventListener('cut:open-source-monitor', revealSourceMonitor)
    return () => document.removeEventListener('cut:open-source-monitor', revealSourceMonitor)
  }, [onTab])

  return (
    <div className="leftpanel" data-cut-leftpanel>
      <LeftTabs tab={tab} onTab={onTab} assetCount={assetCount} onCollapse={onCollapse} />

      <div className="lp__body">
        {/* Both panes stay mounted; display toggles so neither loses its state. */}
        <div className={paneClass('transcript')} id={panelIdOf(TAB_ID_BASE, 'transcript')}>
          <Transcript
            project={project}
            ops={ops}
            playheadMs={playheadMs}
            transcripts={transcripts}
            selectedClipId={selectedClipId}
            onCutWords={onCutWords}
            onRestore={onRestore}
            onSeek={onSeek}
            onProjectChanged={onProjectChanged}
          />
        </div>
        <div className={paneClass('assets')} id={panelIdOf(TAB_ID_BASE, 'assets')}>
          <Assets
            project={project}
            projectScope={projectScope}
            doctor={doctor}
            playheadMs={playheadMs}
            onProjectChanged={onProjectChanged}
            onSequenceChanged={onSequenceChanged}
            sourceNavigation={sourceNavigation}
          />
        </div>
        <div className={`${paneClass('generate')} lp__pane--generate`} id={panelIdOf(TAB_ID_BASE, 'generate')}>
          <GenerateTemplatesWorkspace
            project={project}
            projectScope={projectScope}
            playheadMs={playheadMs}
            selectedClipId={selectedClipId}
            onInserted={onProjectChanged}
            activeTab={generateTab}
            onTab={onGenerateTab}
          />
        </div>
        <div className={paneClass('projects')} id={panelIdOf(TAB_ID_BASE, 'projects')}>
          <ProjectsPanel
            onReopen={onReopenProject}
            currentName={project?.name ?? null}
            currentProjectOpen={project !== null}
            active={tab === 'projects'}
            b5Receipt={project?.portable_b5_receipt ?? null}
            projectScope={projectScope}
            projectRevision={project?.project_revision ?? null}
          />
        </div>
        {/* The Find pane — a sub-toggle over the embedded media, moment, and
            cross-sequence metadata search surfaces. The tab is permanent; its body mounts only
            when active except Find moment, which keeps project search state.
            Generated-media placement: Generate used to be a third Find sub-tab, but it CREATES media
            (assets.generate) rather than searching — it is now a permanent left tab
            beside project-local Assets. */}
        <div className={`${paneClass('find')} lp__pane--find`} id={panelIdOf(TAB_ID_BASE, 'find')}>
            <div className="lp__subtabs" data-cut-find-surface={findSurface}>
              <Tabs
                label="Find"
                variant="pill"
                value={findSurface}
                onChange={(value) => onFindSurface(value as FindSurface)}
                tabs={[
                  { value: 'find-media', label: 'Find media', icon: <Icon name="search" size={14} tone="brand" />, props: { 'data-cut-find-tab': 'find-media', 'data-cut-manual-id': 'cut.left.find.media' } },
                  { value: 'find-moment', label: 'Find moment', icon: <Icon name="search" size={14} tone="asset" />, props: { 'data-cut-find-tab': 'find-moment', 'data-cut-manual-id': 'cut.left.find.moment' } },
                  { value: 'sequence-index', label: 'In timeline', icon: <Icon name="list" size={14} tone="brand" />, tooltip: 'Search clips and markers in every timeline of this project.', props: { 'data-cut-find-tab': 'sequence-index', 'data-cut-manual-id': 'cut.left.sequence_index' } },
                ]}
              />
            </div>
            <div className="lp__find-body">
              {tab === 'find' && findSurface === 'find-media' && <StockDrawer project={project} projectScope={projectScope} importCoordinator={stockImportCoordinator} />}
              <div className={tab === 'find' && findSurface === 'find-moment' ? 'lp__find-moment' : 'lp__pane--hidden'}>
                <SearchDrawer project={project} playheadMs={playheadMs} session={searchSession} active={tab === 'find' && findSurface === 'find-moment'} />
              </div>
              {tab === 'find' && findSurface === 'sequence-index' && <SequenceIndex project={project} onSequenceChanged={onSequenceChanged} />}
            </div>
          </div>
      </div>
    </div>
  )
}
