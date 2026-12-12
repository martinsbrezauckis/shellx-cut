import { createPlayheadSeeks } from './app/playheadSeeks'
// App.tsx — ShellX Cut app shell (UI contract).
// Role: owns the WS connection + the verb-fetched snapshots, lays out the
// shell — 54px top bar / middle (transcript LEFT ~40% | preview RIGHT ~60%
// over timeline, review rail full-height right) / 40px status bar — with
// three draggable, persisted dividers, and routes panel callbacks into VERBS
// (the UI is an API client; no panel mutates
// state locally).
// Dependencies: lib/client (verbs), lib/events (WS), the layout
// folder (splitters + persisted sizes), topbar/, the panels folder, statusbar/. Callers: main.tsx.

import { RecordingInputHookWarning } from './panels/Record/RecordingInputHookWarning'
import { Suspense, lazy, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import {
  callVerb,
  currentEditorProjectOrigin,
  setEditorProjectOrigin,
  type OpRecord,
  type RenderReceipt,
  type Transcript as TranscriptData,
} from './lib/client'
import { events, doctorReportFrom, type CutEvent } from './lib/events'
import { readLatestReceipt, withReceipt } from './lib/latestReceipt'
import {
  applyProjectDelta,
  fetchProjectSync,
  loadProjectHistoryOnce,
  loadProjectOpsPages,
  mergeProjectOps,
  needsColdHistoryLoad,
  projectAfterUnavailableSync,
  projectDeltaChangesState,
  revisionPull,
  type SyncedProject,
} from './lib/projectSync'
import {
  projectReconciliationDelay,
  ProjectSyncCoalescer,
  type RevisionSyncOutcome,
  type RevisionSyncRequest,
} from './lib/projectSyncQueue'
import { fetchDoctor, shouldAutoPopWizard, type DoctorReport } from './lib/doctor'
import KeymapOverlay from './KeymapOverlay'
import type { SettingsCategoryId } from './panels/Environment/settingsModel'
import HighlightOverlay, { type HighlightSpec } from './HighlightOverlay'
import { CommandPalette } from './palette/CommandPalette'
import DropZone from './DropZone'
import type { GenerateWorkspaceTab } from './panels/GenerateTemplates'
import StatusBar from './statusbar'
import TopBar from './topbar'
import { useRecordingExportRefusal } from './app/useRecordingExportRefusal'
import RecordingTopBar from './topbar/RecordingTopBar'
import AppDrawerStack, { type AppDrawer } from './app/AppDrawerStack'
import AppRightRail from './app/AppRightRail'
import AppWorkspace from './app/AppWorkspace'
import { useAppImportEvents } from './app/useAppImportEvents'
import { useAppAsyncBoundary } from './app/useAppAsyncBoundary'
import { useAppLayoutController } from './app/useAppLayoutController'
import { useRecordingWorkspaceNavigation, type RequestLayout } from './app/useRecordingWorkspaceNavigation'
import { recordingNoticeBelongsElsewhere } from './app/recordingSessionModel'
import { projectIdentityKey, projectOriginChanged } from './lib/projectIdentity'
import { useRecordingSession, type FallbackProjectStartOutcome } from './app/useRecordingSession'
import { useShellOpenProject } from './app/useShellOpenProject'
import { RecordingDeliveryProvider } from './app/RecordingDeliveryContext'
import { useRenderQueueOwner } from './topbar/useRenderQueueOwner'
import { RecordingSessionProvider } from './app/RecordingSessionContext'
import RecordingRecoveryNotice from './app/RecordingRecoveryNotice'
import QuitQuestion from './app/QuitQuestion'
import SurfaceLoading from './app/SurfaceLoading'
import { recordExitAnswer } from './app/recordExitAnswer'
import { useRegionCycling } from './ds/containers'
import { announceReason } from './lib/availability/controlRegistry'
import { Button } from './ds/controls'
import './app/quitQuestion.css'
import './app/recordingSession.css'
import { useSourceNavigationController } from './app/useSourceNavigationController'
import { useAppClipboardController } from './app/useAppClipboardController'
import { useAppKeyboardController } from './app/useAppKeyboardController'
import { useAppSurfaceEvents } from './app/useAppSurfaceEvents'
import { useUiCommandController } from './app/useUiCommandController'
import { useUiStatePublisher } from './app/useUiStatePublisher'
import { UpdateStateProvider } from './app/UpdateStateContext'
import { createCutAppRootMountReporter } from './app/startupReadiness'
import { preferredProjectLeftTab, shouldReturnToProjectsAfterResync } from './app/model'
import { maySelectDemoClip, useManualFrontendBridge } from './manual/useManualFrontendBridge'
import { demoClipId } from './manual/demoClip'
import LocalManualPanel from './manual/LocalManualPanel'
import {
  INITIAL_LOCAL_MANUAL_STATE,
  closeLocalManual,
  openLocalManualArticle,
  toggleLocalManual,
} from './manual/localManualState'
import { isEmbeddedManualFrontend } from './manual/protocol'
import UserActionFeedback from './components/UserActionFeedback'
import OddProjectSizeNotice from './components/OddProjectSizeNotice'
import ProjectChangeRefusalBanner from './components/ProjectChangeRefusalBanner'
import { publishUserActionMessage, runUserVerb } from './lib/userActionFeedback'
import { historyRefusalSentence } from './panels/Review/useUndoRedoAvailability'
import { mediaScopeOf, setActiveMediaScope } from './lib/mediaScope'
import type { AgentChatPrefill } from './lib/evidenceAttachments'
import { OfflineMediaProvider } from './app/OfflineMediaContext'
import { VolumeAutomationProvider } from './app/VolumeAutomationContext'
import { AppAvailabilityProvider } from './lib/availability'
import { ProjectSessionFenceContext } from './ds/inputs/ProjectSessionFence'
import { createStockImportCoordinator, type StockImportCoordinator } from './panels/Stock/importCoordinator'

const EnvironmentPanel = lazy(() =>
  import('./panels/Environment').then((module) => ({ default: module.EnvironmentPanel })),
)
const StartWizard = lazy(() =>
  import('./panels/Environment').then((module) => ({ default: module.StartWizard })),
)

export default function App() {
  return <UpdateStateProvider><Editor /></UpdateStateProvider>
}

function Editor() {
  // F6 and Shift+F6 move between the panels (once, here).
  useRegionCycling()
  // The manual shell already owns the documentation rail around its embedded
  // real editor. A nested local panel there would be redundant and obscure the
  // exact control the outer manual is revealing.
  const embeddedManualFrontend = isEmbeddedManualFrontend()
  const [localManual, setLocalManual] = useState(INITIAL_LOCAL_MANUAL_STATE)
  const appRootMountReporter = useRef<((node: HTMLDivElement | null) => void) | null>(null)
  if (appRootMountReporter.current === null) {
    appRootMountReporter.current = createCutAppRootMountReporter(() => events.reportCutAppMounted())
  }
  // The Find-media panel is intentionally remounted as its Find sub-surface
  // changes, and AppWorkspace itself swaps for Library/Record. Keep the one
  // active import coordinator here, at the app lifetime, so a remount cannot
  // admit a second assets.fetch before the first response settles.
  const stockImportCoordinatorRef = useRef<StockImportCoordinator | null>(null)
  if (stockImportCoordinatorRef.current === null) {
    stockImportCoordinatorRef.current = createStockImportCoordinator()
  }
  const stockImportCoordinator = stockImportCoordinatorRef.current
  // --- server-truth snapshots (refreshed via verbs + WS events) -------------
  const [project, setProject] = useState<SyncedProject | null>(null)
  const [ops, setOps] = useState<OpRecord[]>([])
  const [receipts, setReceipts] = useState<RenderReceipt[]>([])
  const [transcripts] = useState<Record<string, TranscriptData>>({})
  // --- UI-local view state (mirrored to the server via ui_state pushes) -----
  const [playheadMs, setPlayheadMs] = useState(0)
  const [seekRevision, setSeekRevision] = useState(0)
  const [selectedClipIds, setSelectedClipIds] = useState<string[]>([])
  // Export RANGE [in,out] painted on the ruler (drag-select). The explicit span
  // "Save as clip" / Render section uses — no clip selection, no 30s fallback.
  const [exportRange, setExportRange] = useState<[number, number] | null>(null)
  // connection + job pills live in statusbar/ (self-subscribed to `events`)
  // --- Environment doctor (the start wizard + Settings>Environment) ----------
  const [doctor, setDoctor] = useState<DoctorReport | null>(null)
  const doctorRef = useRef<DoctorReport | null>(null)
  const asyncBoundary = useAppAsyncBoundary()
  const [wizardOpen, setWizardOpen] = useState(false)
  const [envOpen, setEnvOpen] = useState(false)
  const envOpenRef = useRef(false)
  envOpenRef.current = envOpen
  const [envCategory, setEnvCategory] = useState<SettingsCategoryId>('overview')
  // A stable identity for Settings reads that are tied to an open project. It
  // changes on a confirmed switch/close, never on ordinary project deltas.
  const [projectSession, setProjectSession] = useState(0)
  const projectSessionRef = useRef(0)
  const committedProjectSession = useRef(projectSession)
  useLayoutEffect(() => {
    committedProjectSession.current = projectSession
    setEditorProjectOrigin(project?.project_identity?.origin_path_sha256)
  }, [projectSession, project?.project_identity?.origin_path_sha256])
  useLayoutEffect(() => {
    // Until the reset commits, an old form's separate Save/Apply button is also
    // stale. Stop user input at document capture before it reaches that button.
    const stopStaleInput = (event: Event) => {
      if (projectSessionRef.current === committedProjectSession.current) return
      event.preventDefault()
      event.stopImmediatePropagation()
    }
    const types = ['pointerdown', 'pointerup', 'click', 'keydown', 'keyup', 'beforeinput', 'input', 'change', 'focusout', 'submit']
    types.forEach((type) => document.addEventListener(type, stopStaleInput, true))
    return () => types.forEach((type) => document.removeEventListener(type, stopStaleInput, true))
  }, [])
  // Frame, proxy, filmstrip and waveform URLs/caches are keyed by asset id, and
  // asset ids repeat between projects: scope them to the open project before any
  // child renders (see lib/mediaScope).
  setActiveMediaScope(mediaScopeOf(project, projectSession))
  const [generateTab, setGenerateTab] = useState<GenerateWorkspaceTab>('templates')
  const agentChatPromptSeq = useRef(0)
  const claimedAgentChatPrefills = useRef(new Set<number>())
  const [agentChatPrefill, setAgentChatPrefill] = useState<AgentChatPrefill | null>(null)
  const agentChatPrefillRef = useRef<AgentChatPrefill | null>(null)
  agentChatPrefillRef.current = agentChatPrefill
  const claimAgentChatPrefill = useCallback((nonce: number): boolean => {
    const current = agentChatPrefillRef.current
    if (!current || current.nonce !== nonce || claimedAgentChatPrefills.current.has(nonce)) return false
    claimedAgentChatPrefills.current.add(nonce)
    while (claimedAgentChatPrefills.current.size > 64) {
      const oldest = claimedAgentChatPrefills.current.values().next().value
      if (oldest === undefined) break
      claimedAgentChatPrefills.current.delete(oldest)
    }
    // The mounted Chat has already copied this exact prompt and target into its
    // project-keyed session. Drop the app-level handoff so a later tab remount
    // cannot overwrite the user's new draft or submit the comment again.
    agentChatPrefillRef.current = null
    setAgentChatPrefill((previous) => previous?.nonce === nonce ? null : previous)
    return true
  }, [])
  // The right-side control drawers (Music, Title, Kinetic captions, Grade) —
  // each a one-verb-convenience scrim modal launched from its natural home
  // (Music/Title from the topbar, Kinetic from the transcript, Grade from the
  // selected clip), not relay-claimed (the verbs are agent-callable directly —
  // zero-local-mutation contract). MUTUALLY EXCLUSIVE: they all dock at the same right-side
  // slot, so exactly ONE is open at a time — a single `activeDrawer` makes
  // opening one close any other (was 4 independent bools → they stacked on top
  // of each other, a reported UX bug). null = none open.
  // 'grade' + 'mixer' are no longer modal drawers; they are the right-sidebar
  // Color / Audio TABS (rightTab). They're dropped from this union; their former
  // launch points (Inspector tools, command palette, the timeline Grade button, the
  // topbar mixer button) now switch the right tab + expand the rail (openRightTab).
  // Generate is the native template/prompt/storyboard workspace. It lives as a
  // project-media-adjacent left tab; provider-backed assets.generate is folded into
  // that workspace's Media subtab.
  const [activeDrawer, setActiveDrawer] = useState<AppDrawer | null>(null)
  const closeDrawer = () => setActiveDrawer(null)
  // Open a right-sidebar tab (Properties · Color · Audio) and ensure the rail
  // is expanded so it's actually visible (the rail defaults collapsed). Used by the
  // Color/Audio launchers that used to open the Grade/Mixer drawers. A plain closure
  // (like toggleLeftTab) so it can reference setLayout declared just below.
  const openRightTab = (t: 'properties' | 'color' | 'audio' | 'chat') =>
    requestLayout((l) => ({ ...l, workspaceMode: 'edit', rightTab: t, railCollapsed: false }))
  useRecordingExportRefusal(project, projectSession, (clipId) => {
    closeDrawer()
    setEnvOpen(false)
    setSelectedClipIds([clipId])
    openRightTab('properties')
  })
  // A topbar launcher TOGGLES its drawer — clicking the active one closes it:
  // "second click closes it"). Distinct drawers replace each other (one slot).
  const toggleDrawer = (d: AppDrawer) => {
    requestLayout((l) => l.workspaceMode === 'library' ? { ...l, workspaceMode: 'edit' } : l)
    setActiveDrawer((cur) => (cur === d ? null : d))
  }
  // Projects remains a left-sidebar destination. Library has its own workspace;
  // opening either from another mode returns the editor shell to a coherent
  // state instead of leaving a hidden rail selection behind it.
  const toggleProjects = () =>
    requestLayout((l) =>
      l.workspaceMode === 'edit' && l.leftTab === 'projects' && !l.leftCollapsed
        ? { ...l, leftCollapsed: true }
        : { ...l, workspaceMode: 'edit', leftTab: 'projects', leftCollapsed: false },
    )
  const toggleLibraryWorkspace = () =>
    requestLayout((l) => ({
      ...l,
      workspaceMode: l.workspaceMode === 'library' ? 'edit' : 'library',
    }))
  // Agent-driven element highlight (ui.highlight). The nonce makes re-highlighting
  // the same target re-trigger the overlay effect.
  const [highlight, setHighlight] = useState<HighlightSpec | null>(null)
  const highlightNonce = useRef(0)
  // The review-comment rail (left side), default hidden so the timeline
  // keeps full width; toggled with `]` or the topbar Review button.
  const [commentsOpen, setCommentsOpen] = useState(false)
  // A comment to focus (select + scroll to) when the rail opens — set by a
  // timeline pin click. Passed as a prop (not an event) because the panel mounts
  // AFTER the rail opens, so an event would fire before its listener attaches.
  const [focusComment, setFocusComment] = useState<{ id: string; n: number } | null>(null)
  // Surface the first-run wizard automatically AT MOST once per session — once
  // dismissed, the user reaches the env via the status-bar chip (never nags).
  const wizardAutoShown = useRef(false)

  /** Re-fetch the doctor (refresh=true forces a re-scan). Used by the wizard /
   *  env "Re-scan" buttons and after a fetch action. */
  const refreshDoctor = useCallback(async (refresh = true) => {
    const token = asyncBoundary.beginDoctor()
    try {
      const d = doctorReportFrom(await fetchDoctor(refresh))
      if (!asyncBoundary.isCurrentDoctor(token)) return doctorRef.current
      if (d) {
        doctorRef.current = d
        setDoctor(d)
      } else if (refresh) {
        publishUserActionMessage('Could not refresh environment checks.')
      }
      return d
    } catch {
      if (asyncBoundary.isCurrentDoctor(token) && refresh) {
        publishUserActionMessage('Could not refresh environment checks: the local engine is unreachable or returned invalid data.')
      }
      return asyncBoundary.isCurrentDoctor(token) ? null : doctorRef.current
    }
  }, [asyncBoundary])

  const openSettings = useCallback((category?: SettingsCategoryId) => {
    setWizardOpen(false)
    if (category) setEnvCategory(category)
    else setEnvCategory('overview')
    envOpenRef.current = true
    setEnvOpen(true)
    void refreshDoctor(false)
  }, [refreshDoctor])

  const { layout, setLayout: setRawLayout, middleRef, mainRef, splitRef, txWidth, railPx, railReserve, dragSplit, dragTimeline, dragRail, keyboardSplitters } =
    useAppLayoutController(projectSession)
  const { admission: recordingWorkspaceAdmission, reportAdmission: reportRecordingWorkspaceAdmission, requestLayout: requestSystemLayout } =
    useRecordingWorkspaceNavigation(layout, setRawLayout)
  // A project switch can finish pulling state after the editor becomes
  // clickable. Count every accepted navigation, including a same-mode click,
  // while lifecycle resets below use the system request without claiming intent.
  const workspaceNavigationEpoch = useRef(0)
  // Whatever route asks (a button, a key, the palette, an agent call to ui.open) and Record must not be
  // left, the refusal says the Record exit sentence once, never silently.
  const exitPhaseRef = useRef(recordingWorkspaceAdmission.phase)
  exitPhaseRef.current = recordingWorkspaceAdmission.phase
  const requestLayout = useCallback<RequestLayout>((update) => {
    const accepted = requestSystemLayout(update)
    if (accepted) workspaceNavigationEpoch.current += 1
    else {
      const answer = recordExitAnswer(exitPhaseRef.current)
      if (answer) announceReason(answer)
    }
    return accepted
  }, [requestSystemLayout])
  const { navigation: sourceNavigation, clearProjectNavigation } = useSourceNavigationController(requestLayout)
  const { clipboardHasContent, clipboardKind, clipboardClipId, clipboardNotice, copyClip, cutClip, pasteClip, clearClipboard } = useAppClipboardController({
    project,
    playheadMs,
    selectedClipIds,
    setSelectedClipIds,
  })
  const openUiSurface = useAppSurfaceEvents({
    setLayout: requestLayout,
    setCommentsOpen,
    setFocusComment,
    setActiveDrawer,
    setGenerateTab,
    setWizardOpen,
    setEnvOpen,
    setEnvCategory,
    onReadDoctor: () => refreshDoctor(false),
    onRefreshDoctor: () => refreshDoctor(true),
    onOpenManual: (featureId) => {
      if (!embeddedManualFrontend) setLocalManual((state) => openLocalManualArticle(state, featureId))
    },
    agentChatPromptSeq,
    setAgentChatPrefill,
    claimAgentChatPrefill,
  })
  const selectedClipIdsRef = useRef<string[]>([])
  selectedClipIdsRef.current = selectedClipIds
  // Only an empty selection is filled: a person's own selection is never replaced by a help entry.
  const selectDemoClip = useCallback((): boolean => {
    if (!maySelectDemoClip(selectedClipIdsRef.current)) return false
    const id = demoClipId(projectRef.current)
    if (!id) return false
    setSelectedClipIds([id])
    return true
  }, [])
  const closeManualDrawer = useCallback((id: string) => setActiveDrawer((cur) => (cur === id ? null : cur)), [])
  useManualFrontendBridge({ openSurface: openUiSurface, selectDemoClip, closeDrawer: closeManualDrawer })
  // Closing the in-app Manual takes back what its entries opened (a menu, a drawer), and nothing of the person's.
  useEffect(() => {
    if (!localManual.open) document.dispatchEvent(new CustomEvent('cut:manual-leave'))
  }, [localManual.open])
  const uiStateRef = useUiStatePublisher({
    layout,
    generateTab,
    wizardOpen,
    envOpen,
    envCategory,
    commentsOpen,
    activeDrawer,
    highlight,
    playheadMs,
    selectedClipIds,
    exportRange,
    project,
  })

  useEffect(() => {
    const onLocalHighlight = (e: Event) => {
      const a = ((e as CustomEvent<Partial<HighlightSpec> & { clear?: boolean }>).detail ?? {}) as Partial<HighlightSpec> & { clear?: boolean }
      if (a.clear || (!a.selector && !a.clip && !a.panel)) {
        setHighlight(null)
        return
      }
      highlightNonce.current += 1
      setHighlight({
        selector: a.selector,
        clip: a.clip,
        panel: a.panel,
        label: a.label,
        description: a.description,
        duration_ms: a.duration_ms,
        dismissOnInteraction: a.dismissOnInteraction,
        scroll: a.scroll,
        n: highlightNonce.current,
      })
    }
    document.addEventListener('cut:local-highlight', onLocalHighlight)
    return () => document.removeEventListener('cut:local-highlight', onLocalHighlight)
  }, [])

  // Out-of-order fetch guard. Snapshot fallbacks and job progress fetches can
  // resolve out of order — a stale snapshot must not clobber a fresher
  // one. The recorder's a_system (system-audio) track is placed LAST, after the
  // screen_record.polish system.wav probe wait, so its op_applied fires several
  // seconds after the video/mic ops; an earlier refetch resolving late would drop it
  // → "the 3rd track shows up late / only after I interact". Tag every refetch; apply
  // only the most-recently-ISSUED one. A later-issued fetch always sees >= the server
  // state of an earlier one, so latest-issued-wins equals newest-state-wins.
  const projectFetchSeq = useRef(0)
  const projectRef = useRef<SyncedProject | null>(project)
  const deltaSinceSnapshot = useRef(0)
  const reconciliationTimer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const scheduleReconciliation = useRef<(deltaApplications: number) => void>(() => undefined)
  const initialHistoryLoaded = useRef(false)
  const historyLoadGeneration = useRef(0)
  const projectSwitchSeq = useRef(0)
  const fullHistoryLoad = useRef<Promise<boolean> | null>(null)
  // A confirmed project change still happened at the backend. While Record
  // owns a capture, defer only the UI/provider reset that would unmount it.
  const deferredProjectChange = useRef(false)
  const resyncAfterIdentityChange = useRef<() => void>(() => undefined)
  const syncRunner = useRef<(request: RevisionSyncRequest) => Promise<RevisionSyncOutcome<SyncedProject | null | undefined>>>(
    async (request) => ({ value: undefined, generation: request.generation }),
  )
  const syncQueue = useRef(new ProjectSyncCoalescer<SyncedProject | null | undefined>(
    (request) => syncRunner.current(request),
    (request, outcome) => (
      request.generation === outcome.generation
      && !request.forceSnapshot
      && request.targetRevision !== undefined
      && outcome.projectRevision === request.targetRevision
    ),
  ))
  useEffect(() => { projectRef.current = project }, [project])

  /** Reset all state that is scoped to the currently open project. This runs
   * before either a known project switch or a reconnect-confirmed close, so
   * every stale snapshot/history completion loses its generation guard. */
  const resetProjectScopedUi = useCallback((showProjects = false) => {
    projectFetchSeq.current += 1
    historyLoadGeneration.current += 1
    fullHistoryLoad.current = null
    deltaSinceSnapshot.current = 0
    if (reconciliationTimer.current) clearTimeout(reconciliationTimer.current)
    reconciliationTimer.current = null
    initialHistoryLoaded.current = false
    projectSessionRef.current += 1
    stockImportCoordinator.setProjectScope(projectSessionRef.current)
    setProjectSession(projectSessionRef.current)
    // Do not render old project fields under the new session while the forced
    // snapshot pull is pending. Their old listeners are fenced until removal.
    setProject(null)
    setOps([])
    setReceipts([])
    setSelectedClipIds([])
    setExportRange(null)
    setPlayheadMs(0)
    setCommentsOpen(false)
    setFocusComment(null)
    setActiveDrawer(null)
    setHighlight(null)
    agentChatPrefillRef.current = null
    setAgentChatPrefill(null)
    clearProjectNavigation()
    clearClipboard()
    if (showProjects) {
      requestSystemLayout((current) => ({
        ...current,
        workspaceMode: 'edit',
        leftTab: 'projects',
        leftCollapsed: false,
      }))
    }
  }, [clearClipboard, clearProjectNavigation, requestSystemLayout, stockImportCoordinator])

  /** Follow one page at a time and merge only when this same project remains
   * current. Cold loads may transfer full history once; reconnects call this
   * only from their known durable cursor after a snapshot fallback. */
  const loadHistoryAfter = useCallback(async (cursor?: string): Promise<boolean> => {
    const generation = historyLoadGeneration.current
    const owner = asyncBoundary.captureOwner()
    try {
      const loaded = await loadProjectOpsPages(
        async (nextCursor) => {
          const result = await callVerb(
            'project.ops',
            nextCursor ? { cursor: nextCursor, limit: 128 } : { limit: 128 },
          )
          if (!asyncBoundary.isCurrentOwner(owner)) return null
          return result.ok && result.result ? result.result : null
        },
        () => asyncBoundary.isCurrentOwner(owner) && generation === historyLoadGeneration.current,
        cursor,
      )
      if (!loaded || !asyncBoundary.isCurrentOwner(owner) || generation !== historyLoadGeneration.current) return false
      setOps((existing) => asyncBoundary.isCurrentOwner(owner) && generation === historyLoadGeneration.current ? mergeProjectOps(existing, loaded.ops) : existing)
      return true
    } catch {
      return false
    }
  }, [asyncBoundary])

  const loadFullHistory = useCallback((): Promise<boolean> => {
    return loadProjectHistoryOnce(fullHistoryLoad, loadHistoryAfter)
  }, [loadHistoryAfter])

  const resetForIncomingProject = (incoming: SyncedProject | { project_identity?: SyncedProject['project_identity'] }): boolean => {
    if (!projectOriginChanged(projectRef.current, incoming)) return false
    if (layout.workspaceMode === 'record' && recordingWorkspaceAdmission.blocked) {
      deferredProjectChange.current = true
      return true
    }
    resetProjectScopedUi()
    projectRef.current = null
    // The current pull belongs to the old generation. Once it settles, make
    // a cold pull under the new generation and load that project's history.
    queueMicrotask(() => resyncAfterIdentityChange.current())
    return true
  }

  /** Apply one bounded server-certified pull. ProjectSyncCoalescer owns the
   * one-in-flight plus one-pending policy around this runner. */
  const runProjectSync = useCallback(async (request: RevisionSyncRequest): Promise<RevisionSyncOutcome<SyncedProject | null | undefined>> => {
    const owner = asyncBoundary.captureOwner()
    const stale = (): RevisionSyncOutcome<SyncedProject | null | undefined> => ({
      value: undefined,
      generation: request.generation,
    })
    const finish = (value: SyncedProject | null | undefined): RevisionSyncOutcome<SyncedProject | null | undefined> => ({
      value,
      generation: request.generation,
      projectRevision: value?.project_revision ?? projectRef.current?.project_revision,
    })
    if (!asyncBoundary.isCurrentOwner(owner) || request.generation !== historyLoadGeneration.current) return stale()
    const id = ++projectFetchSeq.current
    const pull = revisionPull(projectRef.current?.project_revision, request.advertisedPrevious)
    const response = await fetchProjectSync(
      request.forceSnapshot ? undefined : pull.sinceRevision,
    )
    if (!asyncBoundary.isCurrentOwner(owner) || id !== projectFetchSeq.current || request.generation !== historyLoadGeneration.current) return stale()
    if (!response || response.mode === 'no_project') {
      const nextProject = projectAfterUnavailableSync(projectRef.current, response)
      if (response?.mode === 'no_project') {
        if (layout.workspaceMode === 'record' && recordingWorkspaceAdmission.blocked && projectRef.current !== null) {
          deferredProjectChange.current = true
          return finish(nextProject)
        }
        // Repeated no-project replies on a fresh launch are not project
        // switches. Preserve an explicit global Library choice during resync.
        if (projectRef.current !== null) resetProjectScopedUi(true)
        projectRef.current = null
        setProject(null)
      }
      return finish(nextProject)
    }
    if (response.mode === 'snapshot') {
      if (resetForIncomingProject(response.project)) return stale()
      const previousRevision = projectRef.current?.project_revision
      deltaSinceSnapshot.current = 0
      if (reconciliationTimer.current) clearTimeout(reconciliationTimer.current)
      reconciliationTimer.current = null
      projectRef.current = response.project
      setProject(response.project)
      // A snapshot intentionally carries no unbounded journal history. When
      // it replaced a known revision, recover bounded Review pages after
      // that revision so an unsupported delta cannot hide any of its ops.
      if (previousRevision && !request.forceSnapshot && initialHistoryLoaded.current) {
        await loadHistoryAfter(previousRevision)
        if (!asyncBoundary.isCurrentOwner(owner) || request.generation !== historyLoadGeneration.current) return stale()
      }
      return finish(projectRef.current)
    }
    const previous = projectRef.current
    if (!previous) return finish(null)
    if (resetForIncomingProject(response.delta)) return stale()
    // Empty deltas merely acknowledge our cached revision. Do not manufacture a
    // new Project object or advance the periodic snapshot counter for them.
    if (!projectDeltaChangesState(response.delta)) return finish(previous)
    const next = applyProjectDelta(previous, response.delta)
    projectRef.current = next
    deltaSinceSnapshot.current += 1
    setProject(next)
    setOps((existing) => asyncBoundary.isCurrentOwner(owner) && request.generation === historyLoadGeneration.current ? mergeProjectOps(existing, response.delta.ops) : existing)
    scheduleReconciliation.current(deltaSinceSnapshot.current)
    return finish(next)
  }, [asyncBoundary, layout.workspaceMode, loadHistoryAfter, recordingWorkspaceAdmission.blocked, resetProjectScopedUi])

  syncRunner.current = runProjectSync
  const syncProject = useCallback(async (forceSnapshot = false, advertisedPrevious?: string, targetRevision?: string): Promise<SyncedProject | null | undefined> => {
    try {
      return await syncQueue.current.request({
        generation: historyLoadGeneration.current,
        forceSnapshot,
        advertisedPrevious,
        targetRevision,
      })
    } catch {
      return undefined
    }
  }, [])

  const recordingFallbackInFlightRef = useRef(false)
  const handleRecordingProjectOutcome = useCallback(async (outcome: FallbackProjectStartOutcome) => {
    if (outcome === 'begin') {
      recordingFallbackInFlightRef.current = true
      return
    }
    try {
      if (outcome === 'started' || outcome === 'kept' || outcome === 'incomplete' || outcome === 'unknown') {
        await syncProject(true)
      }
    } finally {
      recordingFallbackInFlightRef.current = false
    }
  }, [syncProject])

  // Reconcile only after the delta stream is quiet, except for the large hard
  // cap. The snapshot itself uses the same coalescer as job progress, so it
  // can never race an op pull or multiply into a request storm.
  const queueReconciliation = useCallback((deltaApplications: number) => {
    const delay = projectReconciliationDelay(deltaApplications)
    if (delay == null) return
    if (reconciliationTimer.current) clearTimeout(reconciliationTimer.current)
    const generation = historyLoadGeneration.current
    reconciliationTimer.current = setTimeout(() => {
      reconciliationTimer.current = null
      if (generation !== historyLoadGeneration.current || deltaSinceSnapshot.current === 0) return
      void syncProject(true)
    }, delay)
  }, [syncProject])
  scheduleReconciliation.current = queueReconciliation
  useEffect(() => () => {
    if (reconciliationTimer.current) clearTimeout(reconciliationTimer.current)
    reconciliationTimer.current = null
    // The coalescer may still hold a request across React's StrictMode effect
    // cleanup/remount. Its generation must not become current again merely
    // because the same component refs survived that development remount.
    historyLoadGeneration.current += 1
    projectFetchSeq.current += 1
    projectSwitchSeq.current += 1
    fullHistoryLoad.current = null
    initialHistoryLoaded.current = false
  }, [])

  /** Read the project's newest saved receipt into Review's list, unless the
   * project changed meanwhile (`isCurrent`) or the history was reset (`generation`). */
  const pullLatestReceipt = useCallback(async (isCurrent: () => boolean, generation: number) => {
    const receipt = await readLatestReceipt(() => callVerb('verify.checks', {}))
    if (!receipt || !isCurrent() || generation !== historyLoadGeneration.current) return
    setReceipts((prev) => (generation !== historyLoadGeneration.current ? prev : withReceipt(prev, receipt)))
  }, [])

  /** Full state resync — on connect and after reconnect (WS may have lagged). */
  const resync = useCallback(async () => {
    const token = asyncBoundary.beginResync()
    try {
      const activeProject = await syncProject()
      if (!asyncBoundary.isCurrentResync(token) || activeProject === undefined) return
      const generation = historyLoadGeneration.current
      if (activeProject === null) {
        requestSystemLayout((current) => (
          !shouldReturnToProjectsAfterResync(activeProject, current.workspaceMode)
            ? current
            : current.leftTab === 'projects' && !current.leftCollapsed
              ? current
              : { ...current, leftTab: 'projects', leftCollapsed: false }
        ))
      }
      if (needsColdHistoryLoad(activeProject, initialHistoryLoaded.current)) {
        const loaded = await loadFullHistory()
        if (!asyncBoundary.isCurrentResync(token) || generation !== historyLoadGeneration.current) return
        initialHistoryLoaded.current = loaded
      }
      // Receipts persist on disk (receipts/render_*.json) but receipt_ready
      // only fires once — a tab opened AFTER a render must still see the
      // verdict (open the UI at any moment and see live state).
      // verify.checks{} returns the latest receipt; errors (no project / no
      // renders yet) are the normal empty case.
      await pullLatestReceipt(() => asyncBoundary.isCurrentResync(token), generation)
      if (!asyncBoundary.isCurrentResync(token) || generation !== historyLoadGeneration.current) return
      // Pull the cached environment doctor on (re)connect. Auto-surface the first-run
      // wizard ONCE this session ONLY when the essential dep (ffmpeg) is CONFIRMED
      // missing — readiness tri-state: never on an UNVERIFIED probe-timeout ('unknown'), which
      // must not pop a sticky "essential missing" modal (shouldAutoPopWizard gates
      // this precisely, independent of the broader essential_ok flag).
      const d = await refreshDoctor(false)
      if (!asyncBoundary.isCurrentResync(token) || generation !== historyLoadGeneration.current) return
      if (!envOpenRef.current && shouldAutoPopWizard(d) && !wizardAutoShown.current) {
        wizardAutoShown.current = true
        setWizardOpen(true)
      }
    } catch {
      // Event and panel callbacks intentionally detach resync. A transient
      // transport failure must settle this App-owned task.
    }
  }, [asyncBoundary, loadFullHistory, pullLatestReceipt, refreshDoctor, requestSystemLayout, syncProject])
  resyncAfterIdentityChange.current = () => { void resync() }

  const [recoveryNoticeVisible, setRecoveryNoticeVisible] = useState(false)
  // The odd-size banner shares that one grid row under the top bar (it never floats over the toasts).
  const [oddSizeNoticeVisible, setOddSizeNoticeVisible] = useState(false)
  const [refusalNoticeVisible, setRefusalNoticeVisible] = useState(false)
  // A project named at launch, or by a second launch of the app.
  useShellOpenProject()
  const recordingSession = useRecordingSession({
    project,
    projectSessionRef,
    onProjectStartOutcome: handleRecordingProjectOutcome,
    onResult: () => { void resync() },
  })
  const recordingBannerShown = recordingSession.state.phase !== 'idle' && layout.workspaceMode !== 'record'
    && !recordingNoticeBelongsElsewhere(recordingSession.state, project?.project_identity, projectSession)
  const renderQueueOwner = useRenderQueueOwner(project, projectSession)
  const bannerRowShown = recordingBannerShown || recoveryNoticeVisible || oddSizeNoticeVisible || refusalNoticeVisible

  const playheadSeeks = useMemo(() => createPlayheadSeeks(setPlayheadMs, setSeekRevision), [])
  const onSeek = playheadSeeks.seek
  useUiCommandController({
    stateRef: uiStateRef,
    project,
    setPlayheadMs: onSeek,
    setSelectedClipIds,
    setHighlight,
    highlightNonce,
    openSurface: openUiSurface,
  })

  const enqueueHistoryNav = useCallback((verbName: 'project.undo' | 'project.redo') => {
    const generation = historyLoadGeneration.current
    const origin = currentEditorProjectOrigin()
    asyncBoundary.enqueueHistory(() => generation === historyLoadGeneration.current, async () => {
      const result = await callVerb(verbName, { expected_project_origin_sha256: origin })
      if (generation !== historyLoadGeneration.current) return
      if (!result.ok) {
        // Never a silent refusal (the greying contract (GREYING.md) P6): the same
        // words as the greyed Edit history button, or the engine's plain reason.
        publishUserActionMessage(historyRefusalSentence(verbName, result.error), { source: verbName, code: result.error?.code ?? null })
        return
      }
      // History navigation only changes project state. Keep it serialized,
      // but do not put the next undo/redo behind reconnect-only receipt and
      // environment-doctor probes from the broader resync routine.
      await syncProject()
    }, () => publishUserActionMessage('Could not navigate project history: the local engine is unreachable or returned invalid data.'))
  }, [asyncBoundary, syncProject])

  useAppImportEvents({ project, onChanged: resync, setLayout: requestLayout })

  // Project SWITCH (New / Open) — a hard reset of all accumulated cross-project
  // state, then a fresh pull. op_ids restart per project (every project's first
  // op is op_000001), so resync()'s reconnect MERGE would KEEP the previous
  // project's ops as "extra" (they don't collide with the new project's single
  // create op) — that leaked the old project's history into the new one's Review
  // feed, and stale receipts/selection/playhead persisted (the "New project →
  // strange left sidebar" bug). REPLACE here, never merge.
  const onProjectSwitched = useCallback(async () => {
    if (layout.workspaceMode === 'record' && recordingWorkspaceAdmission.blocked) {
      deferredProjectChange.current = true
      return
    }
    // Invalidate in-flight snapshots and paged history before awaiting the
    // forced state pull; op ids restart at op_000001 across projects.
    const navigationEpoch = workspaceNavigationEpoch.current
    const owner = asyncBoundary.captureOwner()
    const switchSeq = ++projectSwitchSeq.current
    resetProjectScopedUi()
    const nextProject = await syncProject(true)
    if (!asyncBoundary.isCurrentOwner(owner) || switchSeq !== projectSwitchSeq.current || nextProject === undefined) return
    const generation = historyLoadGeneration.current
    if (workspaceNavigationEpoch.current === navigationEpoch) {
      requestSystemLayout((l) => ({
        ...l,
        leftTab: nextProject ? preferredProjectLeftTab(nextProject) : 'projects',
        leftCollapsed: false,
        workspaceMode: 'edit',
      }))
    }
    if (nextProject) {
      const loaded = await loadFullHistory()
      if (asyncBoundary.isCurrentOwner(owner) && switchSeq === projectSwitchSeq.current && generation === historyLoadGeneration.current) initialHistoryLoaded.current = loaded
      // The switch emptied Review's render history; the project keeps its
      // receipts on disk, so read the newest one back (receipt_ready fires only
      // for renders made while the app is open).
      await pullLatestReceipt(() => asyncBoundary.isCurrentOwner(owner) && switchSeq === projectSwitchSeq.current, generation)
    }
  }, [asyncBoundary, layout.workspaceMode, loadFullHistory, pullLatestReceipt, recordingWorkspaceAdmission.blocked, resetProjectScopedUi, requestSystemLayout, syncProject])
  useEffect(() => {
    if (recordingWorkspaceAdmission.blocked || !deferredProjectChange.current) return
    deferredProjectChange.current = false
    void onProjectSwitched()
  }, [onProjectSwitched, recordingWorkspaceAdmission.blocked])

  const onSequenceChanged = useCallback(async () => {
    setSelectedClipIds([])
    setExportRange(null)
    setPlayheadMs(0)
    clearClipboard()
    await resync()
  }, [clearClipboard, resync])

  // WS lifecycle: connect once, resync on every (re)open, fold events in.
  useEffect(() => {
    const offStatus = events.onStatus((s) => {
      if (s === 'open') void resync()
    })
    const offEvents = events.subscribe((ev: CutEvent) => {
      switch (ev.type) {
        case 'op_applied':
          // Pull from our cached revision even when the event predecessor does
          // not match it: that deliberately missed-event gap is then repaired
          // by the server's bounded delta or snapshot fallback.
          setOps((existing) => mergeProjectOps(existing, [ev.op]))
          void syncProject(false, ev.from_revision, ev.revision)
          break
        case 'job_progress':
          // Import-chain (probe→proxy→filmstrip→ready) and the background ENRICH
          // job (transcribe→perception, decoupled complete as JOB
          // progress, NOT ops — so no op_applied fires to refresh the project.
          // Without this the transcript panel stays "transcribe pending" and the
          // preview stays "PROXY RENDERING…" until a manual reload, even though
          // the data is ready (asset.transcript/proxy get set mid-chain). Re-fetch
          // as either chain advances (and on any job finishing) so the UI
          // converges live. These snapshots share the revision coalescer: a
          // progress burst has one in-flight snapshot plus at most one trailing
          // snapshot. Job PILLS render in statusbar/ (self-subscribed).
          if (ev.kind === 'import_chain' || ev.kind === 'enrich' || ev.terminal) {
            void syncProject(true)
          }
          break
        case 'render_done':
          break // receipts arrive via receipt_ready; pills via statusbar/
        case 'receipt_ready':
          // Deduplicate by render_id — the same guard the resync path uses.
          // (:143). Without it a receipt the resync already folded in (a tab
          // opened after the render) would re-append when receipt_ready fires,
          // producing a duplicate receipt card.
          setReceipts((prev) =>
            prev.some((p) => p.render_id === ev.receipt.render_id) ? prev : [...prev, ev.receipt],
          )
          break
        case 'ui_state':
          // Echo of our own pushes (the server rebroadcasts ui_state) —
          // agent-driven view changes arrive as ui_command below.
          break
        case 'project_changed':
          // Project create/open/close can originate from REST, CLI, MCP, or
          // another UI client. Refresh the visible workspace even though these
          // transitions do not append a project op.
          if (recordingFallbackInFlightRef.current) {
            if (ev.open) void syncProject(true)
            break
          }
          void onProjectSwitched()
          break
        case 'doctor_updated':
          // The env changed (a fetch completed, or a refresh). Update the cards
          // live; re-surface the wizard ONLY if an essential just went CONFIRMED
          // missing and we never showed it (we never re-nag after a dismiss).
          // readiness tri-state: shouldAutoPopWizard requires ffmpeg === 'missing', so an
          // UNVERIFIED ('unknown') re-scan timeout never pops the modal.
          asyncBoundary.supersedeDoctor()
          doctorRef.current = ev.report
          setDoctor(ev.report)
          if (!envOpenRef.current && shouldAutoPopWizard(ev.report) && !wizardAutoShown.current) {
            wizardAutoShown.current = true
            setWizardOpen(true)
          } else if (ev.report.essential_ok) {
            // The essential (ffmpeg) just became available — e.g. a system.fetch_tool
            // download finished while the first-run wizard was up. Auto-close the
            // wizard so the user isn't left staring at a now-satisfied gate.
            setWizardOpen((open) => (open ? false : open))
          }
          break
      }
    })
    events.connect()
    return () => {
      offStatus()
      offEvents()
    }
  }, [asyncBoundary, onProjectSwitched, resync, syncProject])

  // --- panel callbacks ------------------------------------------------------
  // Playhead and selection are UI-view state, not project mutations. Commit
  // them locally; useUiStatePublisher publishes the resulting observable state
  // to the engine. Calling ui.playhead/ui.select here would relay the command
  // back into this same UI after the state already changed, so the confirmation
  // controller would correctly reject it as an already-applied conflict.
  const onPlaybackSeek = playheadSeeks.playback

  const onSelect = useCallback((clipIds: string[]) => {
    setSelectedClipIds(clipIds)
  }, [])

  const onCutWords = useCallback(
    (asset: string, wordRange: [number, number], rationale?: string) => {
      void runUserVerb(
        'transcript.cut_words',
        { asset, word_range: wordRange, rationale },
        'Could not remove the selected transcript words.',
      )
    },
    [],
  )

  const onRestore = useCallback((opId: string) => {
    void runUserVerb('edit.restore', { op_id: opId }, 'Could not restore that edit.')
  }, [])

  // Linear undo/redo: move the in-memory history cursor (the engine appends a
  // project.undo / project.redo nav op and publishes op_applied, which refreshes
  // the project). Guardrail errors at the baseline / tip are harmless no-ops.
  const onUndo = useCallback(() => {
    enqueueHistoryNav('project.undo')
  }, [enqueueHistoryNav])
  const onRedo = useCallback(() => {
    enqueueHistoryNav('project.redo')
  }, [enqueueHistoryNav])

  useAppKeyboardController({ setLayout: requestLayout, setCommentsOpen, onUndo, onRedo })

  // grid: 54px top bar / 1fr middle / 40px status bar. Middle = left
  // column (transcript|preview split over timeline) + full-height review
  // rail right. Three draggable dividers; sizes persisted via useLayout.
  return (
    <ProjectSessionFenceContext.Provider value={{ rendered: projectSession, current: () => projectSessionRef.current }}>
    <AppAvailabilityProvider doctor={doctor}>
    <OfflineMediaProvider project={project} onProjectChanged={resync}>
    <RecordingSessionProvider session={recordingSession}>
    <RecordingDeliveryProvider project={project}>
    <VolumeAutomationProvider key={projectSession}>
    <div
      ref={embeddedManualFrontend ? undefined : appRootMountReporter.current}
      className="app"
      data-cut-app-root
      data-cut-workspace-mode={layout.workspaceMode}
      data-cut-recording-banner={bannerRowShown ? 'true' : undefined}
      data-cut-drawer={activeDrawer ?? undefined}
    >
      {layout.workspaceMode === 'record' ? (
        <RecordingTopBar
          project={project}
          onProjectChanged={() => void resync()}
          onSequenceChanged={onSequenceChanged}
          doctor={doctor}
          manualOpen={!embeddedManualFrontend && localManual.open}
          onMode={(mode) => { requestLayout((current) => ({ ...current, workspaceMode: mode })) }}
          backDisabled={recordingWorkspaceAdmission.blocked}
          backReason={recordingWorkspaceAdmission.reason}
          backPhase={recordingWorkspaceAdmission.phase}
          onOpenSetup={() => openSettings('general')}
          onOpenManual={() => {
            if (!embeddedManualFrontend) setLocalManual(toggleLocalManual)
          }}
        />
      ) : (
      <TopBar
        embeddedManual={embeddedManualFrontend}
        project={project}
        renderQueueOwner={renderQueueOwner}
        onOpenMusic={() => toggleDrawer('music')}
        onOpenMixer={() => openRightTab('audio')}
        onOpenProjects={toggleProjects}
        onOpenLibrary={toggleLibraryWorkspace}
        onOpenClips={() => toggleDrawer('clips')}
        onOpenAutopilot={() => toggleDrawer('autopilot')}
        onOpenAssemble={() => toggleDrawer('assemble')}
        onOpenRecipes={() => toggleDrawer('recipes')}
        onOpenMask={() => toggleDrawer('mask')}
        onOpenTitle={() => toggleDrawer('title')}
        onToggleComments={() => {
          if (!requestLayout((l) => ({ ...l, workspaceMode: 'edit' }))) return
          setCommentsOpen((v) => !v)
        }}
        commentsOpen={commentsOpen}
        openCommentCount={project?.comments?.filter((c) => c.status === 'open').length ?? 0}
        onProjectChanged={() => void resync()}
        onSequenceChanged={onSequenceChanged}
        playheadMs={playheadMs}
        onSeek={onSeek}
        mode={layout.workspaceMode}
        onMode={(m) => { requestLayout((l) => ({ ...l, workspaceMode: m })) }}
        doctor={doctor}
        onOpenSetup={() => openSettings()}
        onOpenManual={() => {
          if (!embeddedManualFrontend) setLocalManual(toggleLocalManual)
        }}
        manualOpen={!embeddedManualFrontend && localManual.open}
      />
      )}

      {/* One grid row for the recording status and the recovery notice. */}
      <div style={bannerRowShown ? undefined : { display: 'none' }}>
      {recordingBannerShown && (
        <div
          className="app__recording-session"
          data-cut-recording-session={recordingSession.state.phase}
          data-cut-recording-no-project={!project ? 'true' : undefined}
          role="status"
        >
          <span>{recordingSession.state.message}</span>
          <RecordingInputHookWarning input={recordingSession.state.inputHook} saved={Boolean(recordingSession.state.rawPath)} />
          {recordingSession.state.indicatorWarning && <span> · {recordingSession.state.indicatorWarning}</span>}
          {(recordingSession.state.phase === 'recording' || recordingSession.state.phase === 'recovery' || (recordingSession.state.phase === 'starting' && recordingSession.state.captureId)) && (
            <Button size="sm" data-cut-action="record-session-stop" onClick={() => void (recordingSession.state.recoveryAction === 'check_status' ? recordingSession.refreshStopStatus() : recordingSession.stop())}>
              {recordingSession.state.phase !== 'recovery' ? 'Stop' : recordingSession.state.recoveryAction === 'retry_stop' ? 'Retry Stop' : 'Check status'}
            </Button>
          )}
          {/* Record opens without a project too: it makes its own when a capture starts */}
          <Button size="sm" data-cut-action="record-session-open" onClick={() => requestLayout((current) => ({ ...current, workspaceMode: 'record' }))}>Open Record</Button>
        </div>
      )}

      <RecordingRecoveryNotice projectKey={projectIdentityKey(project)} onVisibleChange={setRecoveryNoticeVisible} />
      <OddProjectSizeNotice settings={project?.settings} onVisibleChange={setOddSizeNoticeVisible} />
      <ProjectChangeRefusalBanner projectKey={projectIdentityKey(project)} onVisibleChange={setRefusalNoticeVisible} />
      </div>

      <div
        className={`app__middle${layout.workspaceMode === 'record' ? ' app__middle--record' : ''}`}
        ref={middleRef}
        data-cut-overlay-rail-open={!layout.railCollapsed && !layout.railPinned ? 'true' : undefined}
        style={{ '--cut-overlay-rail-width': `${railPx}px`, '--cut-overlay-rail-reserve': `${railReserve}px` } as CSSProperties}
      >
        <AppWorkspace
          key={project?.project_identity?.origin_path_sha256 ?? 'closed'}
          layout={layout}
          setLayout={requestLayout}
          onRecordWorkspaceAdmission={reportRecordingWorkspaceAdmission}
          sourceNavigation={sourceNavigation}
          mainRef={mainRef}
          splitRef={splitRef}
          txWidth={txWidth}
          dragSplit={dragSplit}
          dragTimeline={dragTimeline}
          splitterKeys={keyboardSplitters}
          project={project}
          projectScope={projectSession}
          doctor={doctor}
          ops={ops}
          transcripts={transcripts}
          playheadMs={playheadMs}
          selectedClipIds={selectedClipIds}
          exportRange={exportRange}
          clipboardHasContent={clipboardHasContent}
          clipboardKind={clipboardKind}
          clipboardClipId={clipboardClipId}
          commentsOpen={commentsOpen}
          focusComment={focusComment}
          generateTab={generateTab}
          onGenerateTab={setGenerateTab}
          onCutWords={onCutWords}
          onRestore={onRestore}
          onSeek={onSeek}
          onPlaybackSeek={onPlaybackSeek}
          seekRevision={seekRevision}
          onSelect={onSelect}
          onExportRange={setExportRange}
          onCopyClip={copyClip}
          onCutClip={cutClip}
          onPasteClip={pasteClip}
          onCollapseComments={() => setCommentsOpen(false)}
          onReopenProject={() => void onProjectSwitched()}
          onLibraryAddedToProject={() => void resync()}
          onSequenceChanged={onSequenceChanged}
          onRecordClipAdded={() => void resync()}
          onOpenOutputSettings={() => openSettings('general')}
          stockImportCoordinator={stockImportCoordinator}
        />

        <AppRightRail
          hidden={layout.workspaceMode !== 'edit'}
          layout={layout}
          setLayout={requestLayout}
          dragRail={dragRail}
          railPx={railPx}
          railKeys={keyboardSplitters.rail}
          project={project}
          projectSession={projectSession}
          currentProjectSession={() => projectSessionRef.current}
          projectRevision={project?.project_revision ?? null}
          doctor={doctor}
          ops={ops}
          receipts={receipts}
          selectedClipId={selectedClipIds[0] ?? null}
          playheadMs={playheadMs}
          onSeek={onSeek}
          agentChatPrefill={agentChatPrefill}
          onUndo={onUndo}
          onRedo={onRedo}
        />
      </div>

      <div className="app__status">
        {/* StatusBar: self-subscribes to events for connection + job
            pills; receipts/playhead/selection passed down. */}
        <StatusBar
          project={project}
          receipts={receipts}
          playheadMs={playheadMs}
          selectedClipIds={selectedClipIds}
          opsCount={ops.length}
          doctor={doctor}
          clipboardNotice={clipboardNotice}
          onOpenEnvironment={(category) => openSettings(category)}
        />
      </div>
      {/* `?` keyboard-map modal — self-contained, any scope */}
      <KeymapOverlay />

      {/* Cmd-K / Ctrl-K command palette — the agent-native verb launcher.
          Self-contained: owns its open state and the global hotkey. */}
      <CommandPalette recordExitPhase={recordingWorkspaceAdmission.phase} />

      {/* Agent-driven element highlight (ui.highlight) — an outline + description
          chip over whatever control the agent is driving (guided demos / debug). */}
      <HighlightOverlay spec={highlight} onClear={() => setHighlight(null)} />

      <LocalManualPanel
        open={!embeddedManualFrontend && localManual.open}
        requestedFeatureId={localManual.requestedFeatureId}
        requestId={localManual.requestId}
        onClose={() => setLocalManual(closeLocalManual)}
      />

      {/* Desktop drag-drop media import (Tauri only). With no project, the first
          supported file creates one and becomes its timeline. */}
      <DropZone
        project={project}
        onChanged={() => void resync()}
        onProjectCreated={() => void onProjectSwitched()}
      />

      {/* Environment surfaces — first-run wizard (auto on missing essential) and
          Settings>Environment drawer (status-bar chip). Both render the SAME
          EnvCards; both are ui.open-drivable + reported in ui.state. */}
      {wizardOpen && (
        <Suspense fallback={<SurfaceLoading />}>
          <StartWizard report={doctor} onRefresh={() => refreshDoctor(true)} onClose={() => setWizardOpen(false)} />
        </Suspense>
      )}
      {envOpen && (
        <Suspense fallback={<SurfaceLoading />}>
          <EnvironmentPanel
            report={doctor}
            onRefresh={() => refreshDoctor(true)}
            onClose={() => setEnvOpen(false)}
            initialCategory={envCategory}
            onCategoryChange={setEnvCategory}
            assetPaths={Object.fromEntries(Object.entries(project?.assets ?? {}).map(([id, asset]) => [id, asset.path]))}
            hasProject={project != null}
            projectSession={projectSession}
            onOpenAssets={() => {
              if (!requestLayout((current) => ({ ...current, workspaceMode: 'edit', leftTab: 'assets', leftCollapsed: false }))) return
              setEnvOpen(false)
            }}
            onOpenRecording={() => {
              if (!requestLayout((current) => ({ ...current, workspaceMode: 'record' }))) return
              setEnvOpen(false)
            }}
          />
        </Suspense>
      )}

      <AppDrawerStack
        activeDrawer={activeDrawer}
        project={project}
        selectedClipId={selectedClipIds[0] ?? null}
        playheadMs={playheadMs}
        onSeek={onSeek}
        onProjectSwitched={onProjectSwitched}
        onClose={closeDrawer}
      />
      <UserActionFeedback />
      {/* At the root, so no bar or panel clips the question. */}
      <QuitQuestion />
    </div>
    </VolumeAutomationProvider>
    </RecordingDeliveryProvider>
    </RecordingSessionProvider>
    </OfflineMediaProvider>
    </AppAvailabilityProvider>
    </ProjectSessionFenceContext.Provider>
  )
}
