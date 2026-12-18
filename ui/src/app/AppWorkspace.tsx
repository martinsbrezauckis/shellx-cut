import { Suspense, lazy, useRef, type RefObject } from 'react'
import type { OpRecord, Project, Transcript as TranscriptData } from '../lib/client'
import type { DoctorReport } from '../lib/doctor'
import { Resizer } from '../ds/containers'
import { EdgeTab } from '../ds/controls'
import { useCoveredInert } from './useCoveredInert'
import SurfaceLoading from './SurfaceLoading'
import type { AppLayoutKeys } from './useAppLayoutController'
import type { LayoutState } from '../layout/useLayout'
import type { GenerateWorkspaceTab } from '../panels/GenerateTemplates'
import type { SourceNavigationState } from './useSourceNavigationController'
import type { StockImportCoordinator } from '../panels/Stock/importCoordinator'
import type { RecordingWorkspaceAdmission } from '../panels/Record/recordingWorkspaceAdmission'
import type { RequestLayout } from './useRecordingWorkspaceNavigation'
import Preview from '../panels/Preview'
import Timeline from '../panels/Timeline'
import { useMediaIntelligence } from '../panels/Search/useMediaIntelligence'

const Comments = lazy(() => import('../panels/Comments'))
const RecordWorkspace = lazy(() => import('../panels/Record'))
const LeftPanel = lazy(() => import('../panels/LeftPanel'))
const LibraryWorkspace = lazy(() => import('../panels/Library/LibraryWorkspace'))

interface AppWorkspaceProps {
  layout: LayoutState
  setLayout: RequestLayout
  sourceNavigation: SourceNavigationState | null
  mainRef: RefObject<HTMLDivElement | null>
  splitRef: RefObject<HTMLDivElement | null>
  txWidth: string
  dragSplit: (clientX: number, clientY: number) => void
  dragTimeline: (clientX: number, clientY: number) => void
  /** Keyboard and double-click reset of the two splitters (sizes in px). */
  splitterKeys: AppLayoutKeys
  project: Project | null
  projectScope: number
  doctor: DoctorReport | null
  ops: OpRecord[]
  transcripts: Record<string, TranscriptData>
  playheadMs: number
  selectedClipIds: string[]
  exportRange: [number, number] | null
  clipboardHasContent: boolean
  clipboardKind: 'video' | 'audio' | null
  clipboardClipId: string | null
  commentsOpen: boolean
  focusComment: { id: string; n: number } | null
  generateTab: GenerateWorkspaceTab
  onGenerateTab: (tab: GenerateWorkspaceTab) => void
  onCutWords: (asset: string, wordRange: [number, number], rationale?: string) => void
  onRestore: (opId: string) => void
  onSeek: (atMs: number) => void
  onPlaybackSeek: (atMs: number, observedSeekRevision: number) => boolean
  seekRevision: number
  onSelect: (clipIds: string[]) => void
  onExportRange: (range: [number, number] | null) => void
  onCopyClip: (clipId: string) => boolean
  onCutClip: (clipId: string) => void
  onPasteClip: (target?: { atMs: number; trackId: string }) => void
  onCollapseComments: () => void
  onReopenProject: () => void
  onLibraryAddedToProject: () => void
  onSequenceChanged: () => void | Promise<void>
  onRecordClipAdded: () => void
  onOpenOutputSettings: () => void
  /** App-shell guard state reported by the mounted focused recorder. */
  onRecordWorkspaceAdmission: (admission: RecordingWorkspaceAdmission) => void
  /** App-lifetime owner for an in-flight Find-media import across workspace remounts. */
  stockImportCoordinator: StockImportCoordinator
}

export default function AppWorkspace({
  layout,
  setLayout,
  sourceNavigation,
  mainRef,
  splitRef,
  txWidth,
  dragSplit,
  dragTimeline,
  splitterKeys,
  project,
  projectScope,
  doctor,
  ops,
  transcripts,
  playheadMs,
  selectedClipIds,
  exportRange,
  clipboardHasContent,
  clipboardKind,
  clipboardClipId,
  commentsOpen,
  focusComment,
  generateTab,
  onGenerateTab,
  onCutWords,
  onRestore,
  onSeek,
  onPlaybackSeek,
  seekRevision,
  onSelect,
  onExportRange,
  onCopyClip,
  onCutClip,
  onPasteClip,
  onCollapseComments,
  onReopenProject,
  onLibraryAddedToProject,
  onSequenceChanged,
  onRecordClipAdded,
  onOpenOutputSettings,
  onRecordWorkspaceAdmission,
  stockImportCoordinator,
}: AppWorkspaceProps) {
  const searchSession = useMediaIntelligence(project, projectScope)
  const recordTimelineDeferred = layout.workspaceMode === 'record'
  const commentsRailRef = useRef<HTMLDivElement>(null)
  // The rail floats over the left of the editor: what it covers is not reachable by keyboard or pointer while it is open.
  useCoveredInert(commentsRailRef, commentsOpen && layout.workspaceMode === 'edit')

  return (
    <>
      {commentsOpen && layout.workspaceMode === 'edit' && (
        <div className="app__comments" data-cut-slide-over="true" ref={commentsRailRef}>
          <Suspense fallback={<SurfaceLoading />}>
            <Comments
              project={project}
              playheadMs={playheadMs}
              selectedClipIds={selectedClipIds}
              selectedRange={exportRange}
              onSeek={onSeek}
              onCollapse={onCollapseComments}
              focus={focusComment}
            />
          </Suspense>
        </div>
      )}
      <div
        className="app__main"
        ref={mainRef}
        data-cut-record-timeline-deferred={recordTimelineDeferred}
        data-cut-record-timeline-compact={false}
      >
        {layout.workspaceMode === 'library' ? (
          <Suspense fallback={<SurfaceLoading label="Opening Library" />}>
            <LibraryWorkspace
              project={project}
              playheadMs={playheadMs}
              sourceNavigation={sourceNavigation?.destination === 'library' ? sourceNavigation : null}
              onAddedToProject={onLibraryAddedToProject}
              onClose={() => setLayout((current) => ({ ...current, workspaceMode: 'edit' }))}
            />
          </Suspense>
        ) : layout.workspaceMode === 'record' ? (
          <div className="app__split app__split--record">
            <Suspense fallback={<SurfaceLoading />}>
              <RecordWorkspace
                project={project}
                onClipAdded={onRecordClipAdded}
                onOpenOutputSettings={onOpenOutputSettings}
                onOpenEdit={() => setLayout((current) => ({ ...current, workspaceMode: 'edit' }))}
                onWorkspaceAdmissionChange={onRecordWorkspaceAdmission}
                hostOs={doctor?.os ?? null}
              />
            </Suspense>
          </div>
        ) : (
          <div className="app__split" ref={splitRef}>
            <div
              className={`app__transcript ${layout.leftCollapsed ? 'app__transcript--collapsed' : ''}`}
              style={layout.leftCollapsed ? undefined : { width: txWidth }}
            >
              <Suspense fallback={<SurfaceLoading />}>
                <LeftPanel
                  project={project}
                  projectScope={projectScope}
                  searchSession={searchSession}
                  doctor={doctor}
                  ops={ops}
                  playheadMs={playheadMs}
                  transcripts={transcripts}
                  selectedClipId={selectedClipIds[0] ?? null}
                  onCutWords={onCutWords}
                  onRestore={onRestore}
                  onSeek={onSeek}
                  tab={layout.leftTab}
                  onTab={(t) => setLayout((l) => ({ ...l, leftTab: t }))}
                  findSurface={layout.findSurface}
                  onFindSurface={(s) => setLayout((l) => ({ ...l, findSurface: s }))}
                  generateTab={generateTab}
                  onGenerateTab={onGenerateTab}
                  onReopenProject={onReopenProject}
                  onProjectChanged={onLibraryAddedToProject}
                  onSequenceChanged={onSequenceChanged}
                  sourceNavigation={sourceNavigation?.destination === 'project' ? sourceNavigation : null}
                  onCollapse={() => setLayout((l) => ({ ...l, leftCollapsed: true }))}
                  stockImportCoordinator={stockImportCoordinator}
                />
              </Suspense>
            </div>
            {layout.leftCollapsed ? (
              <EdgeTab
                side="left" data-cut-action="expand-left"
                word="Sidebar"
                tooltip="Show sidebar (Projects, Assets, Transcript, Generate, Find)"
                aria-label="Show sidebar"
                onClick={() => setLayout((l) => ({ ...l, leftCollapsed: false }))}
              />
            ) : (
              <Resizer axis="x" id="transcript-preview" data-cut-divider="transcript-preview" label="Resize the sidebar" onDrag={dragSplit} {...splitterKeys.split} />
            )}
            <div className="app__preview">
              <Preview
                project={project}
                doctor={doctor}
                playheadMs={playheadMs}
                onSeek={onSeek}
                onPlaybackSeek={onPlaybackSeek}
                seekRevision={seekRevision}
                headOpId={ops.length ? ops[ops.length - 1].op_id : ''}
                selectedClipIds={selectedClipIds}
                exportRange={exportRange}
              />
            </div>
          </div>
        )}
        {layout.workspaceMode !== 'library' && !recordTimelineDeferred && (
          <>
            <Resizer axis="y" id="timeline" data-cut-divider="timeline" label="Resize the timeline" invert onDrag={dragTimeline} {...splitterKeys.timeline} />
            <div className="app__timeline" style={{ height: layout.tlH }}>
              <Timeline
                project={project}
                playheadMs={playheadMs}
                selectedClipIds={selectedClipIds}
                headOpId={ops.length ? ops[ops.length - 1].op_id : ''}
                onSeek={onSeek}
                onSelect={onSelect}
                exportRange={exportRange}
                onExportRange={onExportRange}
                onCopyClip={onCopyClip}
                onCutClip={onCutClip}
                onPasteClip={onPasteClip}
                clipboardHasContent={clipboardHasContent}
                clipboardKind={clipboardKind}
                clipboardClipId={clipboardClipId}
              />
            </div>
          </>
        )}
      </div>
    </>
  )
}
