import { safeSystemTextOrNull } from '../lib/safeSystemText'
import { readUiRecordingRegionState, type UiRecordingRegionState } from './uiRecordingRegionState'
import { recordHotkeyProblem, type RecordHotkeyProblem } from '../lib/recordHotkeyProblem'
import { safeUpdateError, type ShellUpdateState } from '../lib/updateState'
import { KEY_ACTIONS, getBinding } from '../lib/keymap'
import { exportFolderState, type ExportFolderState, type OutputFolderStatus } from '../lib/outputFolderStatus'
import { runningLines } from './quitQuestionModel'
import { readEnvironmentCards, type EnvironmentCardState } from './uiEnvironmentCards'
import { EMPTY_UI_HIGHLIGHT_TARGETS, readUiHighlightTargets, type UiHighlightTargets } from './uiHighlightTargets'
import type { LayoutState } from '../layout/useLayout'
import type { Project } from '../lib/client'
import type { HighlightSpec } from '../HighlightOverlay'
import type { SettingsCategoryId } from '../panels/Environment/settingsModel'
import type { GenerateWorkspaceTab } from '../panels/GenerateTemplates'
import type { AppDrawer } from './AppDrawerStack'
import type { NativeDialogEntry } from '../lib/nativeDialogs'
import type { UiNotice } from '../lib/uiNotices'
import type { ControlEntry } from '../lib/availability/types'
import { readPreviewMediaProblem, readPreviewView, readTimelineView, type PreviewMediaProblemState, type PreviewViewState, type TimelineViewState } from './uiPreviewState'
export { readPreviewMediaProblem, readPreviewView, type PreviewMediaProblemState, type PreviewViewState } from './uiPreviewState'
import type { RecordHotkeyCapability } from '../lib/tauri'
import {
  UI_OPEN_SURFACE_IDS,
  UI_SURFACES,
  type UiSurfaceAction,
  type UiSurfaceDefinition,
} from './uiSurfaceRegistry'

export interface UiDomState {
  recordRegion?: UiRecordingRegionState | null
  theme: 'dark' | 'light'
  activeReviewTab: 'ops' | 'receipts' | 'qc' | 'scopes' | 'diff' | null
  rightBodyTab: LayoutState['rightTab'] | null
  rightBodyStatus: 'loaded' | 'loading' | 'blocked' | 'failed' | null
  rightRecoverySelector: string | null
  dialogs: string[]
  /** Exact About version only when the visible text matches its DOM attribute. */
  aboutVersion: string | null
  /** Build-stamped source identity from the generated document element. */
  uiSourceContentManifestSha256: string | null
  /** The preview monitor's visible media problem (e.g. no H.264 decoder). */
  previewMediaProblem: PreviewMediaProblemState | null
  /** The question shown when the app is closed while an export runs. */
  quitQuestion?: QuitQuestionState | null
  /** What the preview monitor shows, as rendered (null: no monitor). */
  previewView: PreviewViewState | null
  timelineView?: TimelineViewState | null
  /** The Settings tool entries on screen (uiEnvironmentCards.ts). */
  environmentCards?: EnvironmentCardState[]
  highlightTargets?: UiHighlightTargets
}
/** The open "An export is still running" question, as visibly rendered. */
export interface QuitQuestionState {
  message: string
  running: string[]
  choices: ['keep_working', 'quit_and_stop']
}

export interface UiObservableState {
  record_region: UiRecordingRegionState | null
  schema: 'shellx-cut/ui-state/2'
  state_revision: number
  window_visible: boolean
  window_covered?: boolean
  /** Additive v2 field; older clients may omit it. */
  theme: 'dark' | 'light'
  update?: { offered_version: string | null; checking: boolean; installing: boolean; error: string | null } | null
  keymap: { active_profile: null; changed_count: number }
  active_workspace: LayoutState['workspaceMode']
  left: { collapsed: boolean; active_tab: LayoutState['leftTab']; find_surface: LayoutState['findSurface']; generate_tab: GenerateWorkspaceTab }
  right: {
    collapsed: boolean
    pinned: boolean
    active_tab: LayoutState['rightTab']
    body_status: UiDomState['rightBodyStatus']
    recovery_selector: string | null
    review_collapsed: boolean
  }
  /** Additive: the timeline's zoom (null: no timeline on screen). */
  timeline: TimelineViewState | null
  review: { active_tab: UiDomState['activeReviewTab'] }
  /** Additive v2 field for the About version visibly committed by the UI. */
  about: { displayed_version: UiDomState['aboutVersion'] }
  /** Additive debug evidence for the packaged UI bundle rendered by this client. */
  runtime: { ui_source_content_manifest_sha256: UiDomState['uiSourceContentManifestSha256'] }
  /** Additive v2 field: a preview media problem shown on the monitor (null = none). */
  preview: { media_problem: PreviewMediaProblemState | null } & Partial<PreviewViewState>
  overlays: {
    wizard: boolean
    settings: SettingsCategoryId | null
    settings_cards: EnvironmentCardState[]
    comments: boolean
    drawer: AppDrawer | null
    highlight: string | null
    dialogs: string[]
    /** Operating-system dialogs the app opened and is waiting behind (the webview cannot show them). */
    native_dialogs: NativeDialogEntry[]
    /** Additive: the app was asked to close while an export runs and waits for the person. */
    quit_question: QuitQuestionState | null
  }
  /** Additive: how the global record shortcut is registered; `reason` says why it is not. */
  record_hotkey: {
    state: RecordHotkeyCapability['state'] | 'unknown'
    scope: RecordHotkeyCapability['scope'] | 'unknown'
    /** The shell's own sentence, cleaned by safeSystemText: no control characters, at most 160 characters, home paths cut to their last part. */
    reason: string | null
    /** The same story in the page's plain words (what went wrong, what to do next, the system text when the cause is unknown), or null. */
    problem: RecordHotkeyProblem | null
  }
  /** Additive: where exports go as the status bar shows it (folder name only; see lib/outputFolderStatus.ts). */
  export_folder: ExportFolderState | null
  /** Additive: the person-facing notices shown right now (structured, path-free; see lib/uiNotices.ts). */
  notices: UiNotice[]
  /** Additive: the rendered controls and groups that cannot run now, with the
   * person's reason, the rule and the next step (lib/availability/controlRegistry.ts).
   * Ready and hidden controls are not listed. */
  controls: ControlEntry[]
  /** Rendered controls with selectors valid until their DOM nodes are replaced.
   * Reread ui.state after navigation, rerenders, or list changes. */
  highlight_targets: UiHighlightTargets
  open_surface_ids: string[]
  available_surface_ids: string[]
  agent_openable_surface_ids: string[]
  playhead_ms: number
  selected_clip_ids: string[]
  export_range?: [number, number]
  project: { open: boolean; name?: string; active_sequence?: string }
}
export interface UiStateSource {
  revision: number
  updateSnapshot?: ShellUpdateState | null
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
  dom: UiDomState
  nativeDialogs?: readonly NativeDialogEntry[]
  recordHotkey?: RecordHotkeyCapability | null
  notices?: readonly UiNotice[]
  exportFolder?: OutputFolderStatus | null
  controls?: readonly ControlEntry[]
}

function actionIsOpen(action: UiSurfaceAction, state: UiStateSource): boolean {
  switch (action.kind) {
    case 'focus':
      return state.layout.workspaceMode === 'edit'
    case 'left':
      return state.layout.workspaceMode === 'edit'
        && !state.layout.leftCollapsed
        && state.layout.leftTab === action.tab
    case 'find':
      return state.layout.workspaceMode === 'edit'
        && !state.layout.leftCollapsed
        && state.layout.leftTab === 'find'
        && state.layout.findSurface === action.surface
    case 'generate':
      return state.layout.workspaceMode === 'edit'
        && !state.layout.leftCollapsed
        && state.layout.leftTab === 'generate'
        && state.generateTab === action.tab
    case 'workspace':
      return state.layout.workspaceMode === action.workspace
    case 'right':
      return state.layout.workspaceMode === 'edit'
        && !state.layout.railCollapsed
        && state.layout.rightTab === action.tab
        && state.dom.rightBodyTab === action.tab
        && state.dom.rightBodyStatus === 'loaded'
    case 'review':
      return state.layout.workspaceMode === 'edit'
        && !state.layout.railCollapsed
        && state.layout.railPinned
        && state.dom.activeReviewTab === action.tab
    case 'settings':
      return state.envOpen && state.envCategory === action.category
    case 'overlay':
      return action.overlay === 'wizard' ? state.wizardOpen : state.commentsOpen
    case 'drawer':
      return state.activeDrawer === action.drawer
    case 'menu':
      return state.dom.dialogs.includes(`${action.menu}-menu`)
  }
}

export function surfaceIsOpen(surface: UiSurfaceDefinition, state: UiStateSource): boolean {
  return surface.action ? actionIsOpen(surface.action, state) : state.dom.dialogs.includes(surface.id)
}

export function resolveWindowVisibility(pageVisible: boolean, nativeVisible: boolean | null): boolean {
  return nativeVisible ?? pageVisible
}

export function createUiObservableState(source: UiStateSource): UiObservableState {
  const openSurfaceIds = UI_SURFACES
    .filter((entry) => surfaceIsOpen(entry, source))
    .map((entry) => entry.id)
  const highlightTarget = source.highlight?.selector ?? source.highlight?.clip ?? source.highlight?.panel ?? null
  return {
    schema: 'shellx-cut/ui-state/2',
    record_region: source.dom.recordRegion ?? null,
    state_revision: source.revision,
    window_visible: typeof document === 'undefined' || document.visibilityState === 'visible',
    theme: source.dom.theme,
    update: source.updateSnapshot ? {
      offered_version: source.updateSnapshot.status === 'available' ? safeSystemTextOrNull(source.updateSnapshot.version, 64) : null,
      checking: source.updateSnapshot.checking,
      installing: source.updateSnapshot.installing,
      error: source.updateSnapshot.error ? safeUpdateError(source.updateSnapshot.error) : null,
    } : null,
    keymap: { active_profile: null, changed_count: KEY_ACTIONS.filter((action) => getBinding(action.id) !== action.def).length },
    active_workspace: source.layout.workspaceMode,
    left: {
      collapsed: source.layout.leftCollapsed,
      active_tab: source.layout.leftTab,
      find_surface: source.layout.findSurface,
      generate_tab: source.generateTab,
    },
    right: {
      collapsed: source.layout.railCollapsed,
      pinned: source.layout.railPinned,
      active_tab: source.layout.rightTab,
      body_status: source.dom.rightBodyTab === source.layout.rightTab ? source.dom.rightBodyStatus : null,
      recovery_selector: source.dom.rightBodyTab === source.layout.rightTab ? source.dom.rightRecoverySelector : null,
      review_collapsed: source.layout.reviewCollapsed,
    },
    timeline: source.dom.timelineView ?? null,
    review: { active_tab: source.dom.activeReviewTab },
    about: { displayed_version: source.dom.aboutVersion },
    runtime: { ui_source_content_manifest_sha256: source.dom.uiSourceContentManifestSha256 },
    preview: { media_problem: source.dom.previewMediaProblem, ...(source.dom.previewView ?? {}) },
    overlays: {
      wizard: source.wizardOpen,
      settings: source.envOpen ? source.envCategory : null,
      settings_cards: source.envOpen ? source.dom.environmentCards ?? [] : [],
      comments: source.commentsOpen,
      drawer: source.activeDrawer,
      highlight: highlightTarget,
      dialogs: source.dom.dialogs,
      native_dialogs: (source.nativeDialogs ?? []).map((entry) => ({ ...entry })),
      quit_question: source.dom.quitQuestion ?? null,
    },
    record_hotkey: {
      state: source.recordHotkey?.state ?? 'unknown',
      scope: source.recordHotkey?.scope ?? 'unknown',
      reason: safeSystemTextOrNull(source.recordHotkey?.reason),
      problem: recordHotkeyProblem(source.recordHotkey),
    },
    export_folder: exportFolderState(source.exportFolder),
    notices: (source.notices ?? []).map((entry) => ({ ...entry })),
    controls: (source.controls ?? []).map((entry) => ({ ...entry, ...(entry.next ? { next: { ...entry.next } } : {}) })),
    highlight_targets: source.dom.highlightTargets ?? EMPTY_UI_HIGHLIGHT_TARGETS,
    open_surface_ids: openSurfaceIds,
    available_surface_ids: UI_SURFACES.map((entry) => entry.id),
    agent_openable_surface_ids: [...UI_OPEN_SURFACE_IDS],
    playhead_ms: source.playheadMs,
    selected_clip_ids: [...source.selectedClipIds],
    ...(source.exportRange ? { export_range: source.exportRange } : {}),
    project: {
      open: source.project !== null,
      ...(source.project ? { name: source.project.name } : {}),
      ...(source.project?.active_sequence ? { active_sequence: source.project.active_sequence } : {}),
    },
  }
}

export type UiDomDocument = Pick<Document, 'querySelector'> & {
  documentElement?: Pick<HTMLElement, 'dataset'> | null
}

/** Read the version from the badge's rendered text, rejecting the doctor fallback or an attribute mismatch. */
export function readRenderedAboutVersion(documentRef: UiDomDocument = document): string | null {
  const about = documentRef.querySelector<HTMLElement>('[data-cut-about]')
  const version = documentRef.querySelector<HTMLElement>('[data-cut-about-version]')
  if (!about || !version) return null
  const displayed = version.textContent?.trim().replace(/^v/, '').trim()
  const declared = about.dataset.cutAppVersion?.trim()
  return displayed && displayed !== '—' && (!declared || declared === displayed) ? displayed : null
}

/** Read only the generated document marker, never an API or build-time fallback. */
export function readRenderedUiSourceContentManifest(documentRef: UiDomDocument = document): string | null {
  const value = documentRef.documentElement?.dataset.cutUiSourceContentManifestSha256?.trim()
  return typeof value === 'string' && /^[a-f0-9]{64}$/.test(value) ? value : null
}

/** The close-time export question, read from what is rendered. */
export function readQuitQuestion(documentRef: UiDomDocument = document): QuitQuestionState | null {
  const dialog = documentRef.querySelector<HTMLElement>('[data-cut-quit-question]')
  if (!dialog) return null
  // One entry per job: a JSON array the dialog writes from the job records.
  const running = runningLines(dialog.dataset.cutQuitQuestionRunning)
  return {
    message: dialog.dataset.cutQuitQuestionMessage?.trim() ?? '',
    running,
    choices: ['keep_working', 'quit_and_stop'],
  }
}

export function readUiDomState(documentRef: UiDomDocument = document): UiDomState {
  const activeReview = documentRef.querySelector<HTMLElement>('[data-cut-review-tab][aria-selected="true"]')
    ?.dataset.cutReviewTab
  const activeReviewTab = (['ops', 'receipts', 'qc', 'scopes', 'diff'] as const).find((tab) => tab === activeReview) ?? null
  const dialogs = UI_SURFACES
    .filter((entry) => (!('action' in entry) || entry.action.kind === 'menu') && documentRef.querySelector(entry.selector))
    .map((entry) => entry.id)
  const rightTab = documentRef.querySelector<HTMLElement>('[data-cut-right-tab][aria-selected="true"]')?.dataset.cutRightTab
  const rightBodyStatus = rightTab
    ? documentRef.querySelector(`[data-cut-panel-render-blocked="${rightTab}"]`) ? 'blocked'
      : documentRef.querySelector(`[data-cut-panel-render-failed="${rightTab}"]`) ? 'failed'
        : documentRef.querySelector(`[data-cut-right-body-loaded="${rightTab}"]`) ? 'loaded'
          : 'loading'
    : null
  return {
    theme: documentRef.documentElement?.dataset.theme === 'light' ? 'light' : 'dark',
    activeReviewTab,
    rightBodyTab: rightTab === 'properties' || rightTab === 'color' || rightTab === 'audio' || rightTab === 'chat'
      ? rightTab : null,
    rightBodyStatus,
    rightRecoverySelector: rightBodyStatus === 'blocked' || rightBodyStatus === 'failed'
      ? `[data-cut-panel-render-retry="${rightTab}"]`
      : null,
    dialogs,
    aboutVersion: readRenderedAboutVersion(documentRef),
    uiSourceContentManifestSha256: readRenderedUiSourceContentManifest(documentRef),
    previewMediaProblem: readPreviewMediaProblem(documentRef),
    quitQuestion: readQuitQuestion(documentRef),
    previewView: readPreviewView(documentRef),
    timelineView: readTimelineView(documentRef),
    recordRegion: readUiRecordingRegionState(documentRef),
    environmentCards: readEnvironmentCards(documentRef as Partial<Pick<Document, 'querySelectorAll'>>),
    highlightTargets: readUiHighlightTargets(documentRef as Document),
  }
}
