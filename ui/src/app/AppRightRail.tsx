import { Suspense, lazy, useEffect, useLayoutEffect, useMemo, useRef, useState, type Dispatch, type SetStateAction } from 'react'
import type { OpRecord, Project, RenderReceipt } from '../lib/client'
import type { DoctorReport } from '../lib/doctor'
import type { AgentChatPrefill } from '../lib/evidenceAttachments'
import { isEditableTarget } from '../lib/dom'
import { useToolLayoutCommand } from './useToolLayoutCommand'
import { Icon } from '../icons'
import { Resizer } from '../ds/containers'
import { Button, EdgeTab, IconButton, Tabs, tabPanelProps } from '../ds/controls'
import { EmptyState } from '../ds/feedback'
import { AvailabilityGroup } from '../lib/availability'
import SurfaceLoading from './SurfaceLoading'
import NarrowChat, { useNarrowRail } from './NarrowChat'
import { useRailSplit } from './useRailSplit'
import { pressClosesRail } from './railDismiss'
import type { SplitterKeys } from './useAppLayoutController'
import {
  armPanelAttempt,
  confirmPanelPainted,
  disarmPanelAttempt,
  disarmPanelAttemptOnOrderlyUnload,
  isPanelRenderBlocked,
} from '../layout/panelPersistGuard'
import type { LayoutState, RightTab } from '../layout/useLayout'
import PanelErrorBoundary from '../components/PanelErrorBoundary'
import type { ReviewTab, ReviewTabRequest } from '../panels/Review'
import { useAgentChatSession, useAgentModelOverrides } from '../panels/AgentChat/useAgentChatSessions'

const Inspector = lazy(() => import('../panels/Inspector'))
const AgentChat = lazy(() => import('../panels/AgentChat'))
const GradeDrawer = lazy(() => import('../panels/Grade'))
const MixerDrawer = lazy(() => import('../panels/Mixer'))
// The default layout keeps Tools closed. Keep the Review receipt/QC body out
// of the entry chunk until the user opens Tools.
// This lets the real app root commit without parsing an inactive surface.
const Review = lazy(() => import('../panels/Review'))
interface AppRightRailProps {
  /** Keep event bridges mounted while a full workspace temporarily hides the rail. */
  hidden?: boolean
  layout: LayoutState
  setLayout: Dispatch<SetStateAction<LayoutState>>
  dragRail: (clientX: number, clientY: number) => void
  /** The rail's width after the shell's give-way (app/shellColumns.ts); the saved width when absent. */
  railPx?: number
  /** Keyboard range and double-click reset of the rail splitter. */
  railKeys: SplitterKeys
  project: Project | null
  /** App increments this before every confirmed project open/close. */
  projectSession: number
  currentProjectSession: () => number
  /** Ephemeral project.state revision; do not fold it into durable Project. */
  projectRevision?: string | null
  doctor: DoctorReport | null
  ops: OpRecord[]
  receipts: RenderReceipt[]
  selectedClipId: string | null
  playheadMs: number
  onSeek: (atMs: number) => void
  agentChatPrefill: AgentChatPrefill | null
  onUndo: () => void
  onRedo: () => void
}

const rightTabs: ReadonlyArray<readonly [RightTab, string]> = [
  ['properties', 'Properties'],
  ['color', 'Color'],
  ['audio', 'Audio'],
  ['chat', 'Chat'],
]

/** How long after the double-rAF paint proof we wait before declaring the tab
 *  body safely painted. Covers a compositor that dies a frame or two AFTER the
 *  first committed frame. Kept short so a normal app close rarely lands inside the window —
 *  a false positive only costs one honest notice + one click next launch. */
const PANEL_PAINT_SETTLE_MS = 350

/** Rendered as a SIBLING of the active tab body inside the same Suspense, so
 *  its effect runs in the same commit that mounts the (lazy) panel. Two
 *  requestAnimationFrame hops prove a frame containing the panel actually
 *  reached the screen; a settle delay then confirms the attempt. If the
 *  WebKit web process dies while painting a panel under software rendering,
 *  these callbacks never run, the sentinel armed
 *  by AppRightRail survives, and the next launch refuses to restore the tab. */
function PanelPaintConfirm({ tab }: { tab: string }) {
  const [painted, setPainted] = useState(false)
  useEffect(() => {
    setPainted(false)
    let raf2 = 0
    let timer: number | undefined
    const raf1 = requestAnimationFrame(() => {
      raf2 = requestAnimationFrame(() => {
        timer = window.setTimeout(() => {
          confirmPanelPainted(tab)
          setPainted(true)
        }, PANEL_PAINT_SETTLE_MS)
      })
    })
    return () => {
      cancelAnimationFrame(raf1)
      if (raf2) cancelAnimationFrame(raf2)
      if (timer !== undefined) window.clearTimeout(timer)
    }
  }, [tab])
  return painted ? <span hidden data-cut-right-body-loaded={tab} /> : null
}

export default function AppRightRail({
  hidden = false,
  layout,
  setLayout,
  dragRail,
  railPx,
  railKeys,
  project,
  projectSession,
  currentProjectSession,
  projectRevision,
  doctor,
  ops,
  receipts,
  selectedClipId,
  playheadMs,
  onSeek,
  agentChatPrefill,
  onUndo,
  onRedo,
}: AppRightRailProps) {
  const railRef = useRef<HTMLDivElement>(null)
  const railOpen = !layout.railCollapsed
  const railPinned = layout.railPinned
  const narrow = useNarrowRail()
  const split = useRailSplit(railRef, layout, setLayout, !hidden && railOpen && railPinned)
  const [reviewTabRequest, setReviewTabRequest] = useState<ReviewTabRequest | null>(null)
  const {
    session: agentChatSession,
    updateSession: updateAgentChatSession,
    historyStatus: agentChatHistoryStatus,
  } = useAgentChatSession(project, projectSession)
  const { models: agentModels, setModels: setAgentModels } = useAgentModelOverrides(project, projectSession)

  // ---- crash-safe tab mounting ---------------------------------------------
  // A right-tab body that previously took the WebView down (blocklisted by
  // panelPersistGuard) is NOT mounted automatically: an honest notice with a
  // "load anyway" action shows instead. `retryTabs` records the user's/agent's
  // explicit choice to mount it anyway this session.
  const activeTab = layout.rightTab
  const activeTabLabel = rightTabs.find(([id]) => id === activeTab)?.[1] ?? activeTab
  const bodyMounted = !hidden && railOpen && layout.workspaceMode === 'edit'
  const [retryTabs, setRetryTabs] = useState<ReadonlySet<string>>(() => new Set())
  const tabBlocked = useMemo(
    () => bodyMounted && !retryTabs.has(activeTab) && isPanelRenderBlocked(activeTab),
    [bodyMounted, retryTabs, activeTab],
  )

  // Two-phase commit around the mounted tab body: arm the sentinel BEFORE the
  // browser can paint the panel (layout effect = post-commit, pre-paint), and
  // disarm on clean switch-away/unmount. PanelPaintConfirm (inside the
  // Suspense, below) clears it once a painted frame is proven. If the WebKit
  // web process dies in between, no cleanup runs, the sentinel survives, and
  // the NEXT launch boots into Properties instead of the killer panel.
  useLayoutEffect(() => {
    if (!bodyMounted || tabBlocked) return
    armPanelAttempt(activeTab)
    return () => disarmPanelAttempt(activeTab)
  }, [bodyMounted, tabBlocked, activeTab])

  // Orderly unloads (reload/navigation/quit) fire pagehide with JS alive —
  // not the crash class the sentinel hunts. Without this, a reload inside the
  // arm→confirm window would blocklist an innocent tab at the next boot
  // during a normal reload. Once per boot.
  useEffect(() => disarmPanelAttemptOnOrderlyUnload(), [])

  useToolLayoutCommand(setLayout)

  useEffect(() => {
    const requestTab = (tab: ReviewTab, diff?: { from: string; to: string }) => {
      setLayout((l) => ({ ...l, workspaceMode: 'edit', railCollapsed: false, railPinned: true, reviewCollapsed: false }))
      setReviewTabRequest((prev) => ({ tab, diff, nonce: (prev?.nonce ?? 0) + 1 }))
    }
    const onOpenReceipts = () => requestTab('receipts')
    const onOpenReviewTab = (event: Event) => {
      const detail = (event as CustomEvent<ReviewTab | { tab: ReviewTab; from?: string; to?: string }>).detail
      const tab = typeof detail === 'string' ? detail : detail?.tab
      if (tab === 'ops' || tab === 'receipts' || tab === 'qc' || tab === 'scopes' || tab === 'diff') {
        const diff = typeof detail === 'object' && detail.from && detail.to ? { from: detail.from, to: detail.to } : undefined
        requestTab(tab, diff)
      }
    }
    document.addEventListener('cut:open-receipts', onOpenReceipts)
    document.addEventListener('cut:open-review-tab', onOpenReviewTab)
    return () => {
      document.removeEventListener('cut:open-receipts', onOpenReceipts)
      document.removeEventListener('cut:open-review-tab', onOpenReviewTab)
    }
  }, [setLayout])

  useEffect(() => {
    if (hidden || !railOpen || (railPinned && !narrow)) return
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null
      if (isEditableTarget(t)) return
      if (e.key === 'Escape') {
        if (document.querySelector('[data-cut-timeline-automation-menu]:not([hidden]), [data-cut-more-menu]:not([hidden])')) return
        e.preventDefault()
        setLayout((l) => ({ ...l, railCollapsed: true }))
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [hidden, railOpen, railPinned, narrow, setLayout])

  useEffect(() => {
    if (hidden || !railOpen || (railPinned && !narrow)) return
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as HTMLElement | null
      if (!pressClosesRail(target, (inside) => railRef.current?.contains(inside as unknown as Node) ?? false)) return
      setLayout((l) => ({ ...l, railCollapsed: true }))
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    return () => document.removeEventListener('pointerdown', onPointerDown, true)
  }, [hidden, railOpen, railPinned, narrow, setLayout])

  if (hidden) return null

  const railClass = [
    'app__rail',
    layout.railCollapsed ? 'app__rail--collapsed' : '',
    railOpen && railPinned ? 'app__rail--pinned' : '',
    railOpen && !railPinned ? 'app__rail--overlay' : '',
    narrow ? 'app__rail--narrow' : '',
    layout.reviewCollapsed ? 'app__rail--review-collapsed' : '',
  ].filter(Boolean).join(' ')

  return (
    <>
      {narrow && <NarrowChat open={railOpen && activeTab === 'chat'} />}
      {railOpen && railPinned && !narrow && <Resizer axis="x" id="rail" data-cut-divider="rail" invert label="Resize the tools rail" onDrag={dragRail} {...railKeys} />}
      {layout.railCollapsed && (
        <EdgeTab
          side="right" data-cut-action="expand-rail"
          word="Tools"
          badge={selectedClipId ? '1' : undefined}
          tooltip={selectedClipId ? 'Tools — a clip is selected; open Properties, Color, or Audio' : 'Tools — Properties · Color · Audio · Chat'}
          aria-label={selectedClipId ? 'Open tools for selected clip' : 'Open selected-clip tools'}
          data-cut-selected-clip={selectedClipId ?? undefined}
          onClick={() => setLayout((l) => ({ ...l, railCollapsed: false }))}
        />
      )}
      <div
        ref={railRef}
        id="cut-tools-rail"
        className={railClass}
        style={{ width: layout.railCollapsed ? undefined : railPx ?? layout.railW }}
        data-cut-rail-overlay={railOpen && !railPinned ? 'true' : undefined}
        data-cut-rail-pinned={railOpen && railPinned ? 'true' : undefined}
      >
        {!layout.railCollapsed && layout.workspaceMode === 'edit' && (
          <div className="app__inspector" style={railPinned && !layout.reviewCollapsed && split.toolsHeight ? { flexBasis: split.toolsHeight } : undefined}>
            <div className="app__rtab-bar">
              <Tabs
                className="app__rtabs"
                tabs={rightTabs.map(([id, label]) => ({ value: id, label, props: { 'data-cut-right-tab': id } }))}
                label="Selected-clip tool tabs"
                idBase="app-rtab"
                data-cut-right-tabs={layout.rightTab}
                value={layout.rightTab}
                onChange={(id) => setLayout((l) => ({ ...l, rightTab: id as RightTab }))}
              />
              <div className="app__rail-controls" role="group" aria-label="Selected-clip tool layout">
                <IconButton
                  size="xs"
                  variant="quiet"
                  data-cut-rail-pin
                  pressed={railPinned}
                  label="Pin selected-clip tools"
                  tooltip={railPinned ? 'Unpin tools from the layout' : 'Pin tools beside the editor'}
                  icon={<Icon name={railPinned ? 'pin' : 'pinOff'} size={14} />}
                  onClick={() => setLayout((l) => ({ ...l, railPinned: !l.railPinned, railCollapsed: false }))}
                />
                <IconButton
                  size="xs"
                  variant="quiet"
                  data-cut-rail-close
                  label="Close selected-clip tools"
                  tooltip="Close tools"
                  icon={<Icon name="close" size={14} />}
                  onClick={() => setLayout((l) => ({ ...l, railCollapsed: true }))}
                />
              </div>
            </div>
            <div className="app__rail-mode" data-cut-rail-mode role="status" aria-live="polite" aria-label={railPinned ? 'Tools are pinned beside the editor' : 'Tools are in an overlay'}>{railPinned ? 'Pinned' : 'Overlay'}</div>
            <div className="app__rtab-body" {...tabPanelProps('app-rtab', activeTab)}>
              {/* This tab's last mount never confirmed a paint (or its render threw): under software
                  rendering it can blank the whole WebView, so it stays OFF until explicitly requested.
                  The group replaces the body by one sentence and its start button. */}
              <AvailabilityGroup
                id="right-tab-body"
                conditions={{ 'shell.tools-stayed-off': tabBlocked }}
                blocked="replace"
                renderEmpty={(answer, line) => (
                  <EmptyState
                    form="rail"
                    variant="no-content"
                    answer={answer}
                    group={line.group}
                    id={line.id}
                    detail="Your project and edits are safe."
                    data-cut-panel-render-blocked={activeTab}
                    aria-label={`${activeTabLabel} tools not loaded`}
                    action={(
                      <Button
                        variant="cut"
                        data-cut-panel-render-retry={activeTab}
                        onClick={() => setRetryTabs((prev) => new Set(prev).add(activeTab))}
                      >
                        Load {activeTabLabel} tools
                      </Button>
                    )}
                  />
                )}
              >
                <PanelErrorBoundary key={activeTab} tab={activeTab} label={activeTabLabel}>
                  <Suspense fallback={<SurfaceLoading />}>
                    {activeTab === 'properties' && (
                      <Inspector
                        project={project}
                        projectSession={projectSession}
                        currentProjectSession={currentProjectSession}
                        projectRevision={projectRevision}
                        selectedClipId={selectedClipId}
                        playheadMs={playheadMs}
                        onSeek={onSeek}
                        doctor={doctor}
                      />
                    )}
                    {activeTab === 'color' && (
                      <GradeDrawer project={project} clipId={selectedClipId} playheadMs={playheadMs} />
                    )}
                    {activeTab === 'audio' && (
                      <MixerDrawer
                        project={project}
                        playheadMs={playheadMs}
                        headOpId={ops.length ? ops[ops.length - 1].op_id : ''}
                      />
                    )}
                    {activeTab === 'chat' && (
                      <AgentChat
                        project={project}
                        prefill={agentChatPrefill}
                        session={agentChatSession}
                        onSessionChange={updateAgentChatSession}
                        historyStatus={agentChatHistoryStatus}
                        modelOverrides={agentModels}
                        onModelOverridesChange={setAgentModels}
                      />
                    )}
                    <PanelPaintConfirm tab={activeTab} />
                  </Suspense>
                </PanelErrorBoundary>
              </AvailabilityGroup>
            </div>
          </div>
        )}
        {railPinned && project && !layout.reviewCollapsed && <Resizer axis="y" id="tools-review" data-cut-divider="tools-review" label="Resize Tools and Review" onDrag={split.drag} {...split.keys} />}
        {(railPinned || (railOpen && layout.workspaceMode === 'edit')) && (
          <Suspense fallback={<SurfaceLoading label="Loading review" />}>
            <Review
              project={project}
              playheadMs={playheadMs}
              ops={ops}
              receipts={receipts}
              onUndo={onUndo}
              onRedo={onRedo}
              reviewTabRequest={reviewTabRequest}
              collapsed={layout.reviewCollapsed}
              onCollapse={() => setLayout((l) => ({ ...l, reviewCollapsed: !l.reviewCollapsed }))}
            />
          </Suspense>
        )}
      </div>
    </>
  )
}
