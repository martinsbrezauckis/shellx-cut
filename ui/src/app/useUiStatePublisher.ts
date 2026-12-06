import { getShellUpdateState, onDesktopVisibility, onShellUpdateState } from '../lib/tauri'
import type { ShellUpdateState } from '../lib/updateState'
import { useOutputFolderStatus } from '../lib/useOutputFolder'
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'
import type { LayoutState } from '../layout/useLayout'
import type { Project } from '../lib/client'
import { events } from '../lib/events'
import { getOpenNativeDialogs, subscribeNativeDialogs } from '../lib/nativeDialogs'
import { getUiNotices, subscribeUiNotices } from '../lib/uiNotices'
import { getControlEntries, subscribeControlEntries } from '../lib/availability/controlRegistry'
import { useRecordHotkeyCapability } from './useRecordHotkeyCapability'
import type { HighlightSpec } from '../HighlightOverlay'
import type { SettingsCategoryId } from '../panels/Environment/settingsModel'
import type { GenerateWorkspaceTab } from '../panels/GenerateTemplates'
import type { AppDrawer } from './AppDrawerStack'
import {
  createUiObservableState,
  readUiDomState,
  resolveWindowVisibility,
  type UiDomState,
  type UiObservableState,
} from './uiControlState'
import { THEME_CHANGE_EVENT } from '../lib/themePref'
import { notifyUiStateCommitted } from './uiCommandCommit'
import { EMPTY_UI_HIGHLIGHT_TARGETS } from './uiHighlightTargets'

interface UiStatePublisherArgs {
  layout: LayoutState
  generateTab: GenerateWorkspaceTab
  wizardOpen: boolean
  envOpen: boolean
  envCategory: SettingsCategoryId
  commentsOpen: boolean
  activeDrawer: AppDrawer | null
  highlight: HighlightSpec | null
  playheadMs: number
  selectedClipIds: string[]
  exportRange: [number, number] | null
  project: Project | null
}

const EMPTY_DOM: UiDomState = {
  theme: 'dark',
  activeReviewTab: null,
  rightBodyTab: null,
  rightBodyStatus: null,
  rightRecoverySelector: null,
  dialogs: [],
  aboutVersion: null,
  uiSourceContentManifestSha256: null,
  previewMediaProblem: null,
  quitQuestion: null,
  previewView: null,
  highlightTargets: EMPTY_UI_HIGHLIGHT_TARGETS,
}

/** Publish a path-safe, revisioned state snapshot after each React commit.
 * A small DOM observer adds self-owned dialogs and the Review tab without
 * duplicating their local state in App. */
export const UI_DOM_MUTATION_OBSERVER_OPTIONS: MutationObserverInit = {
  subtree: true,
  childList: true,
  characterData: true,
  attributes: true,
  attributeFilter: ['aria-selected', 'aria-label', 'aria-disabled', 'aria-hidden', 'class', 'style', 'disabled', 'hidden', 'inert', 'id', 'role', 'type', 'contenteditable', 'data-cut-action', 'data-cut-app-version', 'data-cut-ui-source-content-manifest-sha256', 'data-cut-preview-media-assets', 'data-cut-preview-mode', 'data-cut-preview-showing', 'data-cut-preview-hidden', 'data-cut-preview-media', 'data-cut-preview-sound', 'data-cut-preview-guides', 'data-cut-timeline-zoom', 'data-cut-timeline-min-zoom', 'data-cut-composed-frame-state', 'data-cut-composed-frame-at', 'data-cut-composed-frame-error', 'data-cut-composed-frame-latency', 'data-cut-quit-question-running', 'data-cut-rec-region-available', 'data-cut-rec-region-recording', 'data-cut-rec-region-state', 'data-cut-rec-region-label', 'data-cut-rec-region-width', 'data-cut-rec-region-height'],
}

export function useUiStatePublisher(args: UiStatePublisherArgs) {
  const revision = useRef(0)
  const [keymapRevision, setKeymapRevision] = useState(0)
  const [updateSnapshot, setUpdateSnapshot] = useState<ShellUpdateState | null>(null)
  const nativeDialogs = useSyncExternalStore(subscribeNativeDialogs, getOpenNativeDialogs)
  const notices = useSyncExternalStore(subscribeUiNotices, getUiNotices)
  const controls = useSyncExternalStore(subscribeControlEntries, getControlEntries)
  const recordHotkey = useRecordHotkeyCapability()
  const exportFolder = useOutputFolderStatus()
  const initialDom = useRef<UiDomState>({ ...EMPTY_DOM, theme: document.documentElement.dataset.theme === 'light' ? 'light' : 'dark' })
  const [dom, setDom] = useState<UiDomState>(initialDom.current)
  const nativeVisible = useRef<boolean | null>(null)
  const nativeCovered = useRef<boolean | null>(null)
  const stateRef = useRef<UiObservableState>(createUiObservableState({
    revision: 0,
    ...args,
    dom: initialDom.current,
  }))

  useEffect(() => {
    const publishVisibility = () => {
      const next = { ...stateRef.current, window_visible: resolveWindowVisibility(document.visibilityState === 'visible', nativeVisible.current), ...(nativeCovered.current === null ? {} : { window_covered: nativeCovered.current }) }
      stateRef.current = next
      events.pushUiState(next)
    }
    document.addEventListener('visibilitychange', publishVisibility)
    const stopNative = onDesktopVisibility((visible, covered) => {
      if (nativeVisible.current === visible && nativeCovered.current === covered) return
      nativeVisible.current = visible
      nativeCovered.current = covered
      publishVisibility()
    })
    return () => { document.removeEventListener('visibilitychange', publishVisibility); stopNative() }
  }, [])

  useEffect(() => {
    let live = true, received = false
    const off = onShellUpdateState((snapshot) => { received = true; if (live) setUpdateSnapshot(snapshot) })
    void getShellUpdateState().then((snapshot) => { if (live && !received) setUpdateSnapshot(snapshot) })
    return () => { live = false; off() }
  }, [])

  useEffect(() => {
    let last = ''
    let queued = false
    const refresh = () => {
      queued = false
      const next = readUiDomState()
      const signature = JSON.stringify(next)
      if (signature !== last) {
        last = signature
        setDom(next)
      }
    }
    const schedule = () => {
      if (queued) return
      queued = true
      window.requestAnimationFrame(refresh)
    }
    refresh()
    const observer = new MutationObserver(schedule)
    observer.observe(document.body, UI_DOM_MUTATION_OBSERVER_OPTIONS)
    document.addEventListener(THEME_CHANGE_EVENT, schedule)
    document.addEventListener('scroll', schedule, true)
    window.addEventListener('resize', schedule)
    const refreshKeymap = () => setKeymapRevision((value) => value + 1)
    document.addEventListener('cut:keymap-changed', refreshKeymap)
    return () => { observer.disconnect(); document.removeEventListener(THEME_CHANGE_EVENT, schedule); document.removeEventListener('scroll', schedule, true); window.removeEventListener('resize', schedule); document.removeEventListener('cut:keymap-changed', refreshKeymap) }
  }, [])

  useLayoutEffect(() => {
    revision.current += 1
    const next = createUiObservableState({
      revision: revision.current,
      updateSnapshot,
      ...args,
      dom,
      nativeDialogs,
      recordHotkey,
      notices,
      exportFolder,
      controls,
    })
    next.window_visible = resolveWindowVisibility(next.window_visible, nativeVisible.current)
    if (nativeCovered.current !== null) next.window_covered = nativeCovered.current
    stateRef.current = next
    notifyUiStateCommitted(stateRef)
    events.pushUiState(next)
  }, [
    keymapRevision,
    updateSnapshot,
    args.activeDrawer,
    args.commentsOpen,
    args.envCategory,
    args.envOpen,
    args.exportRange,
    args.generateTab,
    args.highlight,
    args.layout,
    args.playheadMs,
    args.project,
    args.selectedClipIds,
    args.wizardOpen,
    dom,
    nativeDialogs,
    recordHotkey,
    notices,
    exportFolder,
    controls,
  ])

  return stateRef
}
