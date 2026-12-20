import { recordingMarkerAcknowledged } from './recordingMarkerAcknowledged'
import { RecordingInputHookWarning } from './RecordingInputHookWarning'
// panels/Record — full-surface capture: Doctor → start → stop → optional polish.
// It defaults to an open-ended F9-stoppable recording; duration choices are caps.
// Selected monitor/window identities pass through the verb unchanged for native revalidation.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { callVerb, type ControlledVerbArgs, type Project } from '../../lib/client'
import { shouldIgnoreGlobalShortcut } from '../../lib/dom'
import { projectIdentityKey } from '../../lib/projectIdentity'
import { matchesFixedAction } from '../../lib/keymap'
import {
  getRecordHotkeyCapability,
  onRecordHotkeyCapability,
  type RecordHotkeyCapability,
} from '../../lib/tauri'
import { USER_ACTION_FEEDBACK_EVENT, userActionFailureDetail } from '../../lib/userActionFeedback'
import { StudioControls } from './StudioControls'
import type { CameraRead } from './recordingSettingsProps'
import { configLockConditions, recordLockOf } from './recordLock'
import { StudioPreview } from './StudioPreview'
import { RecordingVideoTimerControl } from './RecordingVideoTimerControl'
import { AvailabilityGroup, availabilitySentence, explainIfUnavailable, useAvailability, useControl } from '../../lib/availability'
import { Button, Segmented, Switch } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import { rehearseConditions, startConditions, startSentence, type StartFacts } from './recordingStartAnswer'
import { RegionPickerOverlay } from './RegionPickerOverlay'
import { RecordingRegionControl } from './RecordingRegionControl'
import { useRecordRegionSource } from './useRecordRegionSource'
import { LinuxRegionPicker } from './LinuxRegionPicker'
import type { MonitorInfo, WindowInfo } from './RecordingSourceControl'
import type { RecordingSourceKind } from './regionPickerModel'
import { MicInputControl } from './MicInputControl'
import { SystemAudioProbeControl } from './SystemAudioProbeControl'
import { RecordFrameRateControl } from './RecordFrameRateControl'
import { recordingFrameRateDraftError } from './recordingFrameRate'
import { RecordingCaptureLengthControl } from './RecordingCaptureLengthControl'
import { RecordingCountdownControl } from './RecordingCountdownControl'
import { RecordingCountdownOverlay } from './RecordingCountdownOverlay'
import { RecordingRehearsal } from './RecordingRehearsal'
import { RecordingReadinessSummary } from './RecordingReadinessSummary'
import { RecordingLiveControls } from './RecordingLiveControls'
import { RecordingResumeQuestion } from './RecordingResumeQuestion'
import { usePausedRecordingDraft } from './usePausedRecordingDraft'
import { pausedSettingsRevision, recordingPausedRegionSource } from './recordingResumeSettings'
import { useRecordedElapsed } from './useRecordedElapsed'
import { RecordingAudioMeters } from './RecordingAudioMeters'
import { RecordingCaptureSafetyStatus } from './RecordingCaptureSafetyStatus'
import { RecordingSourceSetup } from './RecordingSourceSetup'
import { RecordingSourcePreview } from './RecordingSourcePreview'
import { RecordingResultPanel } from './RecordingResultPanel'
import { RecordHotkeyControl, RecordHotkeyNotice, recordHotkeyScopeLabel } from './RecordHotkeyNotice'
import { RecordingQualityControl } from './RecordingQualityControl'
import {
  cameraSelectionError,
  NO_CAMERA_CAPABILITY,
  type CameraCapability,
} from './CameraControl'
import { useAppRecordingSession } from '../../app/RecordingSessionContext'
import { useAppRecordingDelivery } from '../../app/RecordingDeliveryContext'
import type { RecordingDraftView } from '../../app/useRecordingSession'
import { doctorAllowsPortalDisplay, normalizeRecordingPresetForStart, type RecordingPreset } from '../../app/recordingPreset'
import { recordingDoctorArgs } from '../../app/recordingDoctorArgs'
import { useRecordingQuality } from './useRecordingQuality'
import { fmtElapsed, recordingInputUnavailable, recordingNotice, type RecordCard } from './recordingUiModel'
import {
  probedAverageCadenceLabel,
  probedRecordingDurationMs,
  requestedCadenceLabel,
  type RecordingCadence,
} from './recordingCadence'
import {
  useRecordingStartAdmission,
} from './recordingStartAdmission'
import {
  recordingWorkspaceAdmission,
  type RecordingWorkspaceAdmission,
} from './recordingWorkspaceAdmission'
import {
  clampCameraSize,
  defaultStudioState,
  placementForPosition,
  STUDIO_POSITIONS,
  type StudioBackground,
  type StudioCameraPosition,
  type StudioCameraShape,
  type StudioEventPayload,
  type StudioState,
} from './studioTypes'
import {
  recordingSceneById,
  resetCameraLayoutForRecordingScene,
  studioStateForRecordingScene,
  type RecordingScenePreset,
} from './recordingScenes'
import { useRecordingScenes } from './useRecordingScenes'
import { useRecordingAudioMeters } from './useRecordingAudioMeters'
import { polledMicrophoneBlock, recordDoctorRead, usesNativeDevicePoll, type ScreenCheck } from './recordDoctorRead'
import './record.css'
export interface RecordProps {
  project: Project | null
  /** Re-sync App state after a polish drops a clip on the timeline. */
  onClipAdded?: () => void
  /** Open Settings at the shared default export folder row. */
  onOpenOutputSettings?: () => void
  onOpenEdit?: () => void
  /** Synchronous admission for a workspace exit that would unmount Record. */
  onWorkspaceAdmissionChange?: (admission: RecordingWorkspaceAdmission) => void
  /** The engine's operating system from the environment report; null until that report has loaded. */
  hostOs?: string | null
}
const UNKNOWN_START_ADMISSION = 'ShellX Cut could not confirm that the last recording started. Restart the app before recording again.'
type Phase = 'idle' | 'recording' | 'finalizing' | 'done' | 'error'

// The start/stop toggle binding uses one key rather than a multi-key chord. The
// desktop shell registers F9 as a GLOBAL OS hotkey (lib.rs) so it toggles even
// while another app is focused — essential for a recorder, whose own window is
// backgrounded the whole time it captures other apps. The same F9 also works as
// an in-page keydown FALLBACK here, covering the focused-window case and the
// plain web/dev build (where there is no shell to register the OS-level hotkey).
const SHORTCUT_LABEL = 'F9'

/** Keep the shared failure notice and agent reason, but not its raw engine wording. */
async function runRecordingEvent(name: 'screen_record.studio_event', args: ControlledVerbArgs<'screen_record.studio_event'>, fallback: string) {
  try {
    const result = await callVerb(name, args)
    const detail = userActionFailureDetail(name, result, fallback)
    if (detail) document.dispatchEvent(new CustomEvent(USER_ACTION_FEEDBACK_EVENT, {
      detail: { ...detail, message: recordingNotice(detail.message, fallback), source: name, code: result.error?.code ?? null },
    }))
    return result
  } catch {
    document.dispatchEvent(new CustomEvent(USER_ACTION_FEEDBACK_EVENT, {
      detail: { message: `Could not reach the recorder. ${fallback}`, source: name, code: 'engine_unreachable' },
    }))
    return null
  }
}

export default function Record({ project, onClipAdded, onOpenOutputSettings, onOpenEdit, onWorkspaceAdmissionChange, hostOs = null }: RecordProps) {
  const projectKey = projectIdentityKey(project)
  const session = useAppRecordingSession()
  const draftViewRef = useRef<RecordingDraftView | null>(session.draftView)
  const draftView = draftViewRef.current
  const [cards, setCards] = useState<RecordCard[]>([])
  const [videoEncoder, setVideoEncoder] = useState<unknown>(null)
  const [ready, setReady] = useState<boolean | null>(null)
  // `start_allowed` is deliberately narrower than Doctor `ready`: on Linux,
  // Start is the user-initiated portal picker while Doctor stays unknown/non-green.
  const [startAllowed, setStartAllowed] = useState<boolean | null>(null)
  const [screenCheck, setScreenCheck] = useState<ScreenCheck | null>(null)
  const [doctorReadError, setDoctorReadError] = useState(false)
  // Monitor PICKER: the doctor's enumerated displays (empty on single-display /
  // Linux), and the chosen 1-based monitor index (null = primary / engine default).
  const [monitors, setMonitors] = useState<MonitorInfo[]>([])
  const [monitorIdx, setMonitorIdx] = useState<number | null>(draftView?.monitorIdx ?? null)
  const [monitorTargetId, setMonitorTargetId] = useState<string | null>(draftView?.monitorTargetId ?? null)
  // Region selections are transient; only the native picker can issue a ticket.
  const [sourceKind, setSourceKind] = useState<RecordingSourceKind>(draftView?.sourceKind ?? 'display')
  // Window picker: the doctor's enumerated app windows and the chosen opaque
  // native target id. A Window source with null has an explicit no-selection
  // state; it must never silently fall back to Display capture.
  const [windows, setWindows] = useState<WindowInfo[]>([])
  const [windowCaptureSupported, setWindowCaptureSupported] = useState<boolean | null>(null)
  const [windowTargetId, setWindowTargetId] = useState<string | null>(draftView?.windowTargetId ?? null)
  const [cameraCapability, setCameraCapability] = useState<CameraCapability>(NO_CAMERA_CAPABILITY)
  const [cameraSeparate, setCameraSeparate] = useState(draftView?.cameraSeparate ?? (session.draft ?? session.preset)?.cameraSeparate ?? true)
  const [cameraDeviceId, setCameraDeviceId] = useState<string | null>(draftView?.cameraDeviceId ?? null)
  const selectedWindowMissing = sourceKind === 'window'
    && windowTargetId !== null
    && !windows.some((window) => window.id === windowTargetId)

  useEffect(() => {
    if (session.state.phase === 'recording' || windowCaptureSupported !== false || sourceKind !== 'window') return
    setSourceKind('display')
    setWindowTargetId(null)
  }, [windowCaptureSupported, sourceKind, session.state.phase])
  // `capMs === null` = open-ended (the default). Otherwise it is the cap in ms.
  const [capMs, setCapMs] = useState<number | null>(draftView?.durationMs ?? null)
  const [fps, setFps] = useState(draftView?.fps ?? 30)
  const doctorTargetRef = useRef({ fps, sourceKind, monitor: monitorIdx, monitorId: monitorTargetId, windowId: windowTargetId })
  doctorTargetRef.current = { fps, sourceKind, monitor: monitorIdx, monitorId: monitorTargetId, windowId: windowTargetId }
  const [customFps, setCustomFps] = useState(draftView?.customFps ?? '')
  const [audio, setAudio] = useState(draftView?.audio ?? true)
  // Capture DESKTOP/SYSTEM audio (game/app sound) as a SEPARATE mixable track.
  // Defaults OFF for safety: desktop audio capture should be an explicit opt-in.
  const [systemAudio, setSystemAudio] = useState(draftView?.systemAudio ?? false)
  const [audioProbeRunning, setAudioProbeRunning] = useState(false)
  const [micTestRunning, setMicTestRunning] = useState(false)
  const [polledBlock, setPolledBlock] = useState<ReturnType<typeof polledMicrophoneBlock>>()
  const [microphoneRefreshSequence, setMicrophoneRefreshSequence] = useState(0)
  const inputUnavailable = recordingInputUnavailable(cards)
  const [keys, setKeys] = useState(draftView?.keys ?? false)
  // RAW CAPTURE mode. false = AUTO-EDIT (the flagship: record → autoedit
  // → polish → a clip on the timeline). true = RAW: keep ALL the same capture options
  // (source, fps, mic + system-audio sources) but on stop SKIP autoedit AND polish —
  // the engine just folds the streams into one raw.mp4 (screen_record.stop{mux_raw}).
  // We surface the file and OFFER to add it as-is; nothing is auto-edited or auto-placed.
  // Default AUTO-EDIT so existing behaviour is unchanged; raw is the explicit opt-in.
  const [rawCapture, setRawCapture] = useState(draftView?.raw ?? false)
  const [standalonePolish, setStandalonePolish] = useState(draftView?.standalone ?? false)
  const savedPresetRef = useRef(session.draft !== undefined ? session.draft : session.preset)
  const savedMonitorAppliedRef = useRef(false)
  useEffect(() => {
    const saved = savedPresetRef.current
    if (!saved || draftViewRef.current) return
    setSourceKind(saved.source.kind === 'portal_display' ? 'display' : saved.source.kind === 'portal_region' ? 'region' : saved.source.kind)
    if (saved.source.kind === 'window') setWindowTargetId(saved.source.windowId)
    else if (saved.source.kind === 'display') setMonitorTargetId(saved.source.monitorId)
    setFps(saved.fps)
    setCapMs(saved.durationMs)
    setAudio(saved.audio)
    setSystemAudio(saved.systemAudio)
    setKeys(saved.keys)
    setRawCapture(saved.raw)
    setStandalonePolish(saved.standalone === true)
    if (saved.cameraId) setCameraDeviceId(saved.cameraId)
  }, [])
  useEffect(() => {
    const saved = savedPresetRef.current
    if (saved?.source.kind !== 'display' || savedMonitorAppliedRef.current) return
    const id = saved.source.monitorId
    const match = monitors.find((monitor) => monitor.id === id)
    if (match) { savedMonitorAppliedRef.current = true; setMonitorIdx(match.index) }
  }, [monitors])
  useEffect(() => {
    if (monitorTargetId || monitorIdx === null) return
    const id = monitors.find((monitor) => monitor.index === monitorIdx)?.id
    if (id) setMonitorTargetId(id)
  }, [monitorIdx, monitorTargetId, monitors])
  const selectedMonitorCurrent = monitorTargetId !== null
    && monitors.some((monitor) => monitor.index === monitorIdx && monitor.id === monitorTargetId)
  const [studio, setStudio] = useState<StudioState>(() => draftView?.studio ?? defaultStudioState())
  // React may evaluate a functional state updater more than once in development
  // StrictMode. Keep the current Studio draft explicitly so live controls can
  // calculate their next transform once, update React state, then send exactly
  // one durable event outside React's updater evaluation.
  const studioRef = useRef(studio)
  const cameraLayoutCustomizedRef = useRef(draftView?.cameraLayoutCustomized ?? false)
  const selectedSceneRef = useRef<RecordingScenePreset | null>(null)
  const selectSceneRef = useRef<((sceneId: string) => Promise<void>) | null>(null)
  const updateStudio = useCallback((update: (current: StudioState) => StudioState) => {
    const next = update(studioRef.current)
    studioRef.current = next
    setStudio(next)
    return next
  }, [])
  useEffect(() => {
    studioRef.current = studio
  }, [studio])
  // Server evidence stays separate from the local selector: the UI never
  // relabels the backend integer request or legacy f32 as measured media.
  const [captureCadence, setCaptureCadence] = useState<RecordingCadence | null>(null)
  const {
    capability: qualityCapability, outputSize, profile, resolution: qualityResolution,
    request: qualityRequest, setOutputSize, setProfile,
    setCapability: setQualityCapability, setResolution: setQualityResolution,
    clearResolution: clearQualityResolution,
  } = useRecordingQuality()
  useEffect(() => {
    if (draftViewRef.current) {
      setOutputSize(draftViewRef.current.outputSize)
      setProfile(draftViewRef.current.qualityProfile)
    } else if (savedPresetRef.current?.quality) {
      setOutputSize(savedPresetRef.current.quality.output_size)
      setProfile(savedPresetRef.current.quality.profile)
    }
  }, [setOutputSize, setProfile])
  const [recordHotkeyCapability, setRecordHotkeyCapability] = useState<RecordHotkeyCapability | null>(null)
  const [stopRetryRequired, setStopRetryRequired] = useState(false)
  const delivery = useAppRecordingDelivery()
  const { format: exportFmt, setFormat: setExportFmt, exportNote,
    exportRunning, exportCancelable, exportBlocked, exportClip, cancelExport, rawCopy } = delivery
  // Seconds elapsed in the finalize/bake phase, so the wait is not opaque.
  const [finalizeSec, setFinalizeSec] = useState(0)
  const [phase, setPhase] = useState<Phase>('idle')
  const [sceneCaptureId, setSceneCaptureId] = useState<string | null>(null)
  const cameraAvailability = useAvailability('record.camera')
  const [note, setNoteValue] = useState('')
  const [err, setErrValue] = useState<string | null>(null)
  const setNote = useCallback((value: string) => setNoteValue(recordingNotice(value)), [])
  const setErr = useCallback((value: string | null) => setErrValue(value === null ? null : recordingNotice(value)), [])
  const startAdmission = useRecordingStartAdmission()
  const startAdmissionUnknown = startAdmission === 'unknown'
  const [markerPending, setMarkerPending] = useState(false)
  const [markerConfirmation, setMarkerConfirmation] = useState<string | null>(null)
  const markerConfirmationTimerRef = useRef<number | null>(null)
  const clearMarkerConfirmation = useCallback(() => {
    if (markerConfirmationTimerRef.current !== null) {
      window.clearTimeout(markerConfirmationTimerRef.current)
      markerConfirmationTimerRef.current = null
    }
    setMarkerConfirmation(null)
  }, [])
  const showMarkerConfirmation = useCallback((text: string) => {
    clearMarkerConfirmation()
    setMarkerConfirmation(text)
    markerConfirmationTimerRef.current = window.setTimeout(() => {
      markerConfirmationTimerRef.current = null
      setMarkerConfirmation(null)
    }, 2_000)
  }, [clearMarkerConfirmation])
  useEffect(() => {
    if (phase !== 'recording') clearMarkerConfirmation()
  }, [clearMarkerConfirmation, phase, session.state.captureId])
  useEffect(() => () => {
    if (markerConfirmationTimerRef.current !== null) {
      window.clearTimeout(markerConfirmationTimerRef.current)
      markerConfirmationTimerRef.current = null
    }
  }, [])
  const previewRecordingScene = useCallback((sceneId: string) => {
    updateStudio((current) => studioStateForRecordingScene(recordingSceneById(sceneId), current, cameraLayoutCustomizedRef.current))
  }, [updateStudio])
  const {
    capability: sceneCapability,
    selectedScene,
    startConfig: sceneStartConfig,
    status: sceneStatus,
    timer: sceneTimer,
    timerStatus: sceneTimerStatus,
    recovery: sceneRecovery,
    setDoctorCapability: setDoctorSceneCapability,
    refreshRecovery: refreshSceneRecovery,
    selectScene,
    selectTimer: selectSceneTimer,
    controlTimer: controlSceneTimer,
    markCaptureStarted: markSceneCaptureStarted,
  } = useRecordingScenes({
    projectOpen: Boolean(project),
    recording: phase === 'recording',
    captureId: sceneCaptureId,
    onPreviewScene: previewRecordingScene,
  })
  selectedSceneRef.current = selectedScene
  selectSceneRef.current = selectScene
  const recoveryRetryRef = useRef(false); recoveryRetryRef.current = sceneRecovery.state === 'error' || (sceneRecovery.state === 'checking' && recoveryRetryRef.current)
  const savedSceneAppliedRef = useRef(false)
  useEffect(() => {
    if (savedSceneAppliedRef.current) return
    savedSceneAppliedRef.current = true
    const saved = savedPresetRef.current
    const scene = saved?.scenes as { initial_scene_id?: string } | undefined
    const sceneId = draftViewRef.current?.sceneId ?? scene?.initial_scene_id
    if (sceneId) void selectScene(sceneId)
    else if (saved?.cameraId && !saved.raw) void selectScene('presenter-corner')
  }, [selectScene])
  const recordingPause = session.recordingPause
  const pausedSettings = phase === 'recording' && recordingPause.state === 'paused' ? recordingPause.settings : undefined
  const [screenOffAtCut, setScreenOffAtCut] = useState(false)
  const [pausedMicDevice, setPausedMicDevice] = useState<string>()
  const [portalChoiceBusy, setPortalChoiceBusy] = useState(false)
  const [portalChoiceKind, setPortalChoiceKind] = useState<'display' | 'window' | null>(null)
  const portalChoicePending = useRef(false)
  const pausedSettingsCurrent = useRef(Boolean(pausedSettings))
  pausedSettingsCurrent.current = Boolean(pausedSettings)
  useEffect(() => {
    if (recordingPause.state === 'recording' || !session.state.captureId) {
      setPausedMicDevice(undefined)
      setScreenOffAtCut(false)
      setPortalChoiceKind(null)
    }
  }, [recordingPause.state, session.state.captureId])
  const panelRef = useRef<HTMLElement>(null)
  const chooseResumeSource = () => {
    setScreenOffAtCut(false)
    recordingPause.dismissQuestion()
    requestAnimationFrame(() => {
      const source = panelRef.current?.querySelector<HTMLElement>('[data-cut-rec-source-kind-button][aria-pressed="true"]')
      source?.focus()
    })
  }
  const { sourcePreview, nativeRegion, portalRegion, usesPortalRegion, region, regionSource } = useRecordRegionSource({
    project, session, sourceKind,
    monitors: sourceKind === 'display' && monitorTargetId && !selectedMonitorCurrent ? [] : monitors,
    monitorIdx, windows, windowTargetId, recording: phase === 'recording',
    pausedCaptureId: pausedSettings ? session.state.captureId : null,
  })
  const controlWithRegionHandoff = useCallback(async (request?: Parameters<typeof recordingPause.control>[0]) => {
    if (portalChoicePending.current) return false
    const portalSelection = request?.mode !== 'camera_only' && Boolean(pausedSettings)
      && sourceKind === 'region' && usesPortalRegion && portalRegion.confirmed
    if (!portalSelection) return recordingPause.control(request)
    try {
      sourcePreview.beginPortalRegionHandoff()
    } catch (error) {
      setErr(error instanceof Error ? error.message : 'Choose the recording area again.')
      return false
    }
    const accepted = await recordingPause.control(request)
    portalRegion.consume(accepted)
    return accepted
  }, [pausedSettings, sourceKind, usesPortalRegion, portalRegion, sourcePreview, recordingPause.control])
  const { stage: stagePausedSettings, run: runPauseControl, adoptConfiguredSource } = usePausedRecordingDraft(
    session.state.captureId, recordingPause.state, recordingPause.settings, controlWithRegionHandoff, setErr,
  )
  const choosePausedPortalSource = async (portalKind: 'display' | 'window') => {
    const captureId = session.state.captureId
    if (!captureId || !pausedSettings?.portalChoiceAvailable || portalChoicePending.current) return
    portalChoicePending.current = true
    setPortalChoiceBusy(true)
    setErr(null)
    try {
      await sourcePreview.stop()
      region.cancel()
      const reply = await callVerb('screen_record.configure_paused', {
        capture_id: captureId,
        settings_revision: pausedSettings.revision,
        settings: { source: { kind: 'portal', portal_kind: portalKind } },
      })
      if (captureRef.current !== captureId || !pausedSettingsCurrent.current) return
      const revision = reply.ok ? pausedSettingsRevision(reply.result, captureId) : undefined
      if (revision === undefined) {
        setErr(recordingNotice(reply.error?.message ?? '', 'Could not choose a sharing source. The recording is still paused.'))
        return
      }
      recordingPause.adoptSettingsRevision(captureId, revision)
      adoptConfiguredSource(revision)
      setPortalChoiceKind(portalKind)
      setSourceKind(portalKind)
      setWindowTargetId(null)
    } catch (error) {
      if (captureRef.current === captureId && pausedSettingsCurrent.current) {
        setErr(recordingNotice(error instanceof Error ? error.message : '', 'Could not choose a sharing source. The recording is still paused.'))
      }
    } finally {
      portalChoicePending.current = false
      setPortalChoiceBusy(false)
    }
  }
  const lastPausedRegionSelection = useRef<{ captureId: string; key: string } | null>(null)
  useEffect(() => {
    const captureId = session.state.captureId
    if (!captureId || !pausedSettings || sourceKind !== 'region') {
      lastPausedRegionSelection.current = null
      return
    }
    const identity = project?.project_identity
    const currentProject = identity ? {
      schema: 'shellx-cut/project-identity/1' as const,
      origin_path_sha256: identity.origin_path_sha256,
      project_name: identity.project_name,
    } : null
    const source = recordingPausedRegionSource(regionSource, currentProject)
    const key = source ? JSON.stringify(source) : ''
    if (lastPausedRegionSelection.current?.captureId === captureId
      && lastPausedRegionSelection.current.key === key) return
    lastPausedRegionSelection.current = { captureId, key }
    stagePausedSettings(source ? { source } : {}, !source)
  }, [session.state.captureId, pausedSettings, sourceKind, regionSource, project, stagePausedSettings])
  const recordingAudioMeters = useRecordingAudioMeters(sceneCaptureId, phase === 'recording')
  const admittedSceneCaptureRef = useRef<string | null>(null)
  useEffect(() => {
    const active = session.state
    captureRef.current = active.captureId
    recordStartedAtRef.current = active.startedAt
    setSceneCaptureId(active.captureId)
    setPhase(active.resultProjectIdentity && !delivery.ownsResult ? 'idle'
      : active.phase === 'recovery' ? 'error' : active.phase === 'countdown' || active.phase === 'starting' ? 'idle' : active.phase)
    if (active.phase === 'recording' || active.phase === 'finalizing' || active.phase === 'recovery' || active.phase === 'done') { setRawCapture(active.raw); setStandalonePolish(active.standalone) }
    setStopRetryRequired(active.recoveryAction === 'retry_stop')
    setNote(active.message)
    setErr(active.phase === 'error' || active.phase === 'recovery' ? active.message : null)
    if (active.startResult && active.captureId && admittedSceneCaptureRef.current !== active.captureId) {
      admittedSceneCaptureRef.current = active.captureId
      markSceneCaptureStarted(active.startResult.scenes)
      recordingPause.acknowledgeStart(active.captureId, active.startResult.pause)
    }
    if (!active.captureId && admittedSceneCaptureRef.current) {
      admittedSceneCaptureRef.current = null
      recordingPause.clearCapture()
    }
    setCaptureCadence(active.cadence)
    if (active.quality) setQualityResolution(active.quality)
    else clearQualityResolution()
    const admissionPhase = active.phase === 'countdown' || active.phase === 'starting'
      || active.phase === 'recording' || active.phase === 'finalizing' || active.phase === 'recovery'
      ? active.phase : 'idle'
    onWorkspaceAdmissionChange?.(recordingWorkspaceAdmission(admissionPhase))
  }, [session.state, delivery.ownsResult, markSceneCaptureStarted, onWorkspaceAdmissionChange, recordingPause.acknowledgeStart, recordingPause.clearCapture, setQualityResolution, clearQualityResolution])
  // `elapsed` is the recorded time of the take and stands still while it is paused;
  // `remaining` is the cap countdown (only meaningful when capMs != null).
  const { elapsed, remaining, getRecordedMs, clockWarning } = useRecordedElapsed({
    captureId: session.state.captureId,
    recording: session.state.phase === 'recording',
    startedAt: session.state.startedAt,
    pauseState: recordingPause.state,
    pauseBoundary: recordingPause.boundary,
    capMs,
  })
  useEffect(() => {
    if (session.state.phase !== 'finalizing') { setFinalizeSec(0); return }
    const started = Date.now()
    const timer = window.setInterval(() => setFinalizeSec(Math.floor((Date.now() - started) / 1000)), 500)
    return () => window.clearInterval(timer)
  }, [session.state.phase])
  // Only this stable action belongs to Doctor's mount-time probe.  The hook
  // returns live state as well, so depending on its wrapper object here would
  // recreate `probe` after every Doctor result and continuously re-run it.
  const { setDoctorCapability: setPauseDoctorCapability, resetDoctorCapability: resetPauseDoctorCapability } = recordingPause
  const updateCustomFps = useCallback((value: string) => {
    setCustomFps(value)
    if (err?.startsWith('Frame rate needs correction:')) setErr(null)
  }, [err])
  // An explicit source refresh is an admission decision. A background/device
  // probe that began before it must not re-enable Start while that decision is
  // still pending or has just reported a visible failure.
  const captureSetupRefreshSequenceRef = useRef(0)
  const activeCaptureSetupRefreshRef = useRef<number | null>(null)
  // A refused explicit refresh invalidates the previously enumerated source
  // set. Advisory probes cannot make that stale set startable again; only a
  // later explicit refresh that returns a complete Doctor result clears this
  // epoch barrier.
  const failedCaptureSetupRefreshRef = useRef<number | null>(null)
  const doctorRequestRef = useRef(0)
  const doctorMountedRef = useRef(false)
  useLayoutEffect(() => {
    doctorMountedRef.current = true
    return () => { doctorMountedRef.current = false; ++doctorRequestRef.current }
  }, [])
  // The capture_id of the in-flight recording — drives the manual Stop + shortcut.
  const captureRef = useRef<string | null>(null)
  // While this exact id is non-null, a native capture may still be active.
  // It is released only after screen_record.stop positively acknowledges it.
  const recordStartedAtRef = useRef<number | null>(null)
  // Timestamp of the last F9 toggle. When the Cut window is FOCUSED, one physical
  // F9 press can reach BOTH the global OS hotkey (→ cut:record-hotkey event) AND
  // the in-page keydown — the OS does not swallow a global shortcut for the
  // focused window on most platforms — which would toggle twice and cancel out.
  // Collapsing toggles within a short window to one keeps a single press = a
  // single start/stop, whichever path(s) fire.
  const markerRequestRef = useRef(0)

  const emitStudioEvent = useCallback(async (payload: StudioEventPayload): Promise<boolean> => {
    const captureId = captureRef.current
    const startedAt = recordStartedAtRef.current ?? Date.now()
    if (!captureId || startedAt === null) return false
    const tMs = Math.max(0, Date.now() - startedAt)
    const result = await runRecordingEvent('screen_record.studio_event', {
      capture_id: captureId,
      event: { t_ms: tMs, ...payload },
    }, 'Could not save the live recording change. Check the recording status and try again.')
    if (!result?.ok && captureRef.current === captureId) {
      setNote('Live Studio changes may not replay in polish.')
    }
    return Boolean(result?.ok)
  }, [])

  const setStudioBackground = useCallback((background: StudioBackground) => {
    updateStudio((current) => ({ ...current, background }))
    void emitStudioEvent({ source: 'background', kind: 'style', background })
  }, [emitStudioEvent, updateStudio])

  const stagePausedCamera = useCallback((camera: StudioState['camera'], deviceId: string | null, separate: boolean) => {
    if (!pausedSettings?.cameraChangeAllowed) return
    if (!camera.enabled) {
      stagePausedSettings({ camera: { enabled: false } })
    } else if (deviceId) {
      const { x, y, size, shape } = camera
      stagePausedSettings({ camera: { enabled: true, device_id: deviceId, layout: { x, y, size, shape, presentation: pausedSettings.cameraPresentation ?? (separate ? 'separate' : 'baked') } } })
    }
  }, [pausedSettings, stagePausedSettings])

  const setStudioCameraEnabled = useCallback((enabled: boolean) => {
    if (recordingPause.state === 'paused') {
      if (!pausedSettings?.cameraChangeAllowed) return
      const next = updateStudio((current) => ({ ...current, camera: { ...current.camera, enabled } }))
      stagePausedCamera(next.camera, cameraDeviceId, cameraSeparate)
      return
    }
    void selectSceneRef.current?.(enabled ? 'presenter-corner' : 'screen')
  }, [recordingPause.state, pausedSettings, updateStudio, stagePausedCamera, cameraDeviceId, cameraSeparate])

  const saveCameraTransform = useCallback((camera: StudioState['camera']) => {
    if (recordingPause.state === 'paused') {
      stagePausedCamera(camera, cameraDeviceId, cameraSeparate)
      return
    }
    void emitStudioEvent({ source: 'camera', kind: 'transform', x: camera.x, y: camera.y, size: camera.size, shape: camera.shape })
  }, [recordingPause.state, stagePausedCamera, cameraDeviceId, cameraSeparate, emitStudioEvent])

  const setStudioCameraPosition = useCallback((position: StudioCameraPosition) => {
    cameraLayoutCustomizedRef.current = true
    const next = updateStudio((current) => {
      const placement = placementForPosition(position, current.camera.size)
      return { ...current, camera: { ...current.camera, ...placement, position } }
    })
    saveCameraTransform(next.camera)
  }, [saveCameraTransform, updateStudio])

  const setStudioCameraShape = useCallback((shape: StudioCameraShape) => {
    cameraLayoutCustomizedRef.current = true
    const next = updateStudio((current) => ({
      ...current,
      camera: { ...current.camera, shape },
    }))
    saveCameraTransform(next.camera)
  }, [saveCameraTransform, updateStudio])

  const setStudioCameraSize = useCallback((value: number) => {
    cameraLayoutCustomizedRef.current = true
    const next = updateStudio((current) => {
      const size = clampCameraSize(value)
      const placement = placementForPosition(current.camera.position, size)
      return { ...current, camera: { ...current.camera, ...placement, size } }
    })
    saveCameraTransform(next.camera)
  }, [saveCameraTransform, updateStudio])

  const resetStudioCamera = useCallback(() => {
    cameraLayoutCustomizedRef.current = false
    const next = updateStudio((current) => resetCameraLayoutForRecordingScene(selectedSceneRef.current, current))
    if (recordingPause.state === 'paused') {
      saveCameraTransform(next.camera)
      return
    }
    void emitStudioEvent({ source: 'camera', kind: 'reset' })
  }, [recordingPause.state, saveCameraTransform, emitStudioEvent, updateStudio])

  const addRecordingMarker = useCallback(() => {
    const captureId = captureRef.current
    if (phase !== 'recording' || !captureId) {
      setNote('Start recording before adding a marker.')
      return
    }
    if (markerRequestRef.current !== 0) return
    const markerMs = getRecordedMs()
    const at = fmtElapsed(Math.floor(markerMs / 1000))
    const label = `Marker ${at}`
    const requestId = Date.now()
    markerRequestRef.current = requestId
    setMarkerPending(true)
    void runRecordingEvent('screen_record.studio_event', {
      capture_id: captureId,
      event: {
        t_ms: markerMs,
        source: 'recording',
        kind: 'marker',
        label,
      },
    }, 'Could not save the recording marker. Check the recording status and try again.')
      .then((response) => {
        if (markerRequestRef.current !== requestId) return
        if (response?.ok && recordingMarkerAcknowledged(response.result, label)) {
          showMarkerConfirmation(`Marker added at ${at}`)
        } else if (response?.ok) {
          clearMarkerConfirmation()
          setErr('The marker was not confirmed as saved. Try adding it again.')
        }
      })
      .finally(() => {
        if (markerRequestRef.current !== requestId) return
        markerRequestRef.current = 0
        setMarkerPending(false)
      })
  }, [clearMarkerConfirmation, getRecordedMs, phase, setErr, showMarkerConfirmation])

  const probe = useCallback(async (refreshSequence?: number) => {
    if (refreshSequence === undefined && (
      activeCaptureSetupRefreshRef.current !== null
      || failedCaptureSetupRefreshRef.current === captureSetupRefreshSequenceRef.current
    )) return false
    const request = ++doctorRequestRef.current
    const explicitSequenceAtProbeStart = captureSetupRefreshSequenceRef.current
    const explicitRefreshAtProbeStart = activeCaptureSetupRefreshRef.current
    let res = null
    try {
      // Opening Record, polling and device changes only show readiness, so
      // they use the status read, which never starts a capture or a system
      // prompt. Only the explicit Check (refreshSequence) runs the full check;
      // Start runs it again before recording.
      const response = await callVerb('screen_record.doctor', {
        ...recordingDoctorArgs(doctorTargetRef.current),
        ...(refreshSequence === undefined ? { mode: 'status' as const } : {}),
      })
      if (response.ok) res = recordDoctorRead(response.result)
    } catch {
      // A failed advisory read is a visible unavailable state, never an
      // unhandled rejection from polling or a device-change notification.
    }
    if (!doctorMountedRef.current) return false
    // A newer read replaced this one. An explicit Check that was replaced is not
    // a failure: the newer read owns admission and its own result is reported, so
    // the source control must not show "Could not refresh sources" for it.
    if (request !== doctorRequestRef.current) return refreshSequence !== undefined
    if (refreshSequence !== undefined) {
      // A later explicit refresh owns admission even if its own response has
      // already settled. Never let this older request restore stale sources.
      if (refreshSequence !== captureSetupRefreshSequenceRef.current
        || activeCaptureSetupRefreshRef.current !== refreshSequence) return true
    } else {
      // Polling and device-change probes are advisory. Reject one that began
      // while an explicit refresh was active, or before a newer explicit
      // refresh started, even after that owner has finished.
      if (explicitRefreshAtProbeStart !== null
        || explicitSequenceAtProbeStart !== captureSetupRefreshSequenceRef.current
        || activeCaptureSetupRefreshRef.current !== null
        || failedCaptureSetupRefreshRef.current === captureSetupRefreshSequenceRef.current) {
        return Boolean(res)
      }
    }
    if (res) {
      setDoctorReadError(false)
      setPolledBlock(polledMicrophoneBlock(res))
      setCards(res.cards)
      setVideoEncoder(res.video_encoder)
      setScreenCheck(res.screen_check ?? null)
      setReady(res.ready)
      // A pre-start server predates this field, so its strict `ready` result is
      // the safe fallback; never infer permission from an arbitrary unknown card.
      setStartAllowed(res.start_allowed ?? res.ready)
      const mons = res.monitors ?? []
      setMonitors(mons)
      // App windows for the window picker. Keep a vanished selected identity so
      // the UI can refuse visibly instead of silently falling back to a monitor.
      const wins = res.windows ?? []
      setWindows(wins)
      // Older Doctors omit the field. Preserve their Windows/macOS picker while
      // current Linux Doctor explicitly closes the unsupported source route.
      setWindowCaptureSupported(res.window_capture_supported !== false)
      const camera = res.camera ?? NO_CAMERA_CAPABILITY
      setCameraCapability(camera)
      setCameraDeviceId((previous) => previous ?? (camera.devices[0]?.id ?? null))
      setQualityCapability(res.quality)
      setDoctorSceneCapability(res.scenes)
      setPauseDoctorCapability(res.pause)
      if (refreshSequence !== undefined
        && refreshSequence === captureSetupRefreshSequenceRef.current) {
        failedCaptureSetupRefreshRef.current = null
      }
      // Default the picker to the primary display (else the first), so the chosen
      // index is explicit once there's a list. Empty list ⇒ null (engine primary).
      setMonitorIdx((prev) => {
        if (mons.length === 0) return null
        if (prev !== null) return prev
        return (mons.find((m) => m.primary) ?? mons[0]).index
      })
    } else {
      setDoctorReadError(true)
      setCards([])
      setVideoEncoder(null)
      setMonitors([])
      setWindows([])
      setWindowCaptureSupported(null)
      setReady(null)
      setStartAllowed(false)
      setCameraCapability(NO_CAMERA_CAPABILITY)
      setQualityCapability(undefined)
      setDoctorSceneCapability(undefined)
      setPauseDoctorCapability(undefined)
    }
    return Boolean(res)
  }, [setPauseDoctorCapability, setDoctorSceneCapability, setQualityCapability])
  useLayoutEffect(() => {
    // A still-mounted Record panel may receive a different project. Its old
    // Doctor reply and explicit Refresh no longer own this setup.
    ++doctorRequestRef.current
    ++captureSetupRefreshSequenceRef.current
    activeCaptureSetupRefreshRef.current = null
    failedCaptureSetupRefreshRef.current = null
    setCards([])
    setVideoEncoder(null)
    setMonitors([])
    setWindows([])
    setWindowCaptureSupported(null)
    setCameraCapability(NO_CAMERA_CAPABILITY)
    setQualityCapability(undefined)
    setDoctorSceneCapability(undefined)
    resetPauseDoctorCapability()
    setPolledBlock(undefined)
    setReady(null)
    setScreenCheck(null)
    setStartAllowed(null)
    setDoctorReadError(false)
    void probe()
  }, [probe, projectKey, resetPauseDoctorCapability])

  useEffect(() => {
    if (usesNativeDevicePoll() || !navigator.mediaDevices?.addEventListener) return
    const refreshSources = () => {
      if (phase === 'idle') void probe()
    }
    navigator.mediaDevices.addEventListener('devicechange', refreshSources)
    return () => navigator.mediaDevices.removeEventListener('devicechange', refreshSources)
  }, [phase, probe])

  useEffect(() => {
    const captureEndedDetail = recordingAudioMeters.captureEndDetail
    if (phase !== 'recording' || stopRetryRequired || !sceneCaptureId || !captureEndedDetail) return
    // `screen_record.stop` is recovery-aware: even when the native owner
    // ended first, it can finalize the retained capture directory. A rejected
    // Stop remains retryable only by an explicit user action, never a status loop.
    void session.stop('capture_ended')
    setNote(captureEndedDetail)
  }, [phase, recordingAudioMeters.captureEndDetail, sceneCaptureId, session.stop, stopRetryRequired])

  // RAW mode: import the stopped file and verify actual timeline placement.
  // A prior polished take can already occupy v1, so first-import auto-place
  // alone is not enough for the visible Add to timeline promise.
  const addRawToTimeline = useCallback(async () => {
    if (!await delivery.addRawToTimeline()) return
    onClipAdded?.()
    onOpenEdit?.()
  }, [delivery.addRawToTimeline, onClipAdded, onOpenEdit])

  // Start a capture. Open-ended by default (no duration_ms); a chosen cap is passed
  // as an upper bound AND drives a local countdown that auto-finalizes at the bound.
  const buildPreset = useCallback((): RecordingPreset | null => {
    if (sourceKind === 'window' && !windowCaptureSupported) return null
    const portalDisplay = doctorAllowsPortalDisplay({ start_allowed: startAllowed, monitors, cards })
    const source = sourceKind === 'region'
      ? regionSource
      : sourceKind === 'window'
      ? (windowTargetId ? { kind: 'window' as const, windowId: windowTargetId } : null)
      : selectedMonitorCurrent && monitorTargetId
        ? { kind: 'display' as const, monitorId: monitorTargetId }
        : portalDisplay ? { kind: 'portal_display' as const } : null
    if (!source) return null
    return normalizeRecordingPresetForStart({
      schema: 'shellx-cut/recording-preset/1', source, fps, durationMs: capMs,
      startCountdownSeconds: session.countdownSeconds,
      audio, systemAudio, keys: !rawCapture && keys,
      raw: rawCapture,
      standalone: standalonePolish && !rawCapture,
      cameraSeparate,
      ...(qualityRequest ? { quality: qualityRequest } : {}),
      ...(studio.camera.enabled && cameraDeviceId && !rawCapture ? { cameraId: cameraDeviceId } : {}),
      ...(sceneStartConfig ? { scenes: sceneStartConfig } : {}),
      studio: {
        background: studio.background,
        ...(studio.camera.enabled && cameraDeviceId && !rawCapture
          ? { camera: { x: studio.camera.x, y: studio.camera.y, size: studio.camera.size, shape: studio.camera.shape } }
          : {}),
      },
    })
  }, [regionSource, sourceKind, windowCaptureSupported, monitorIdx, monitors, cards, startAllowed, monitorTargetId, selectedMonitorCurrent, windowTargetId, fps, capMs, audio, systemAudio, keys, rawCapture, standalonePolish, qualityRequest, studio, cameraDeviceId, cameraSeparate, sceneStartConfig, session.countdownSeconds])

  // The facts that decide Start, read each render; the button, Rehearse and the F9 guard all use them.
  const sourceMissing = (sourceKind === 'window' && (!windowCaptureSupported || selectedWindowMissing || !windowTargetId))
    || (sourceKind === 'display' && !selectedMonitorCurrent && !doctorAllowsPortalDisplay({ start_allowed: startAllowed, monitors, cards }))
    || (sourceKind === 'region' && (!region.confirmed || !region.selection))
  const startFacts: StartFacts = {
    starting: session.state.phase === 'countdown' || session.state.phase === 'starting',
    admissionUnknown: startAdmissionUnknown,
    soundTestRunning: audioProbeRunning || micTestRunning,
    frameRateDraft: recordingFrameRateDraftError(customFps, fps) !== null,
    checksRunning: startAllowed === null,
    permissionNeeded: startAllowed === false && screenCheck === 'permission_needed',
    notReady: startAllowed === false,
    keysNeedAccess: !rawCapture && keys && inputUnavailable !== null,
    sourceMissing,
    regionNeedsArea: sourceKind === 'region' && (!region.confirmed || !region.selection),
    pauseNeedsDisplay: false,
    cameraUnusable: cameraSelectionError(
      cameraCapability, studio.camera.enabled, cameraDeviceId, rawCapture,
    ) !== null,
  }
  const startConditionList = startConditions(startFacts)
  const startAnswer = useControl('record-start', startConditionList)
  const captureLengthAnswer = useControl('record-capture-length')
  const systemAudioAnswer = useControl('record-system-audio')
  const modeAutoAnswer = useControl('record-mode-auto')
  const modeRawAnswer = useControl('record-mode-raw')
  const keysAnswer = useControl('record-keys', {
    'record.keys-pause': phase === 'recording' && recordingPause.state === 'paused',
    'record.keys-raw': rawCapture,
    'record.keys-no-access': inputUnavailable !== null && !keys,
  })
  // Conditions that no control can reach (the page repairs them) keep their plain sentence as a last guard.
  const residualStartError = (): string | null => {
    if (studio.camera.enabled && selectedScene.layout.kind !== 'presenter_pip') return 'Wait a moment for the camera scene, then try again.'
    return null
  }
  const preflightStartError = useCallback((): string | null => {
    return startSentence(startConditionList) ?? residualStartError()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [JSON.stringify(startConditionList), studio.camera.enabled, selectedScene.layout.kind])
  useLayoutEffect(() => {
    session.setDraft(preflightStartError() ? null : buildPreset(), {
      sourceKind, monitorIdx, monitorTargetId, windowTargetId, fps, customFps,
      durationMs: capMs, audio, systemAudio, keys, raw: rawCapture, standalone: standalonePolish && !rawCapture,
      cameraSeparate, cameraDeviceId, studio, cameraLayoutCustomized: cameraLayoutCustomizedRef.current,
      sceneId: selectedScene?.id ?? null, pauseEnabled: true,
      outputSize, qualityProfile: profile,
    })
  })
  useEffect(() => {
    session.setStartGuard(preflightStartError)
    return () => session.setStartGuard(null)
  }, [preflightStartError, session.setStartGuard])
  const countdown = {
    seconds: session.countdownSeconds,
    setSeconds: session.setCountdownSeconds,
    remaining: session.state.countdownRemaining,
    active: session.state.phase === 'countdown',
    starting: session.state.phase === 'starting',
    requestStart: () => {
      const error = preflightStartError()
      if (error) { setErr(error); return }
      const preset = buildPreset()
      if (!preset) { setErr('Choose a current exact display or window before recording.'); return }
      session.requestStart(preset)
    },
    cancel: session.cancelCountdown,
  }

  const stop = useCallback(() => { void session.stop() }, [session])

  // The app-level session owns the native and focused-window F9 routes.
  const toggle = useCallback(() => session.toggle(), [session])

  // Capability is displayed as status only. Registration is default-on in the
  // desktop shell and the Record page does not expose an activation switch.
  useEffect(() => {
    let alive = true
    let eventSequence = 0
    const initialSequence = eventSequence
    void getRecordHotkeyCapability().then((capability) => {
      if (alive && eventSequence === initialSequence && capability) setRecordHotkeyCapability(capability)
    })
    const off = onRecordHotkeyCapability((capability) => {
      if (alive) { ++eventSequence; setRecordHotkeyCapability(capability) }
    })
    return () => { alive = false; off() }
  }, [])


  const busy = countdown.active || countdown.starting || phase === 'recording' || phase === 'finalizing'
  // All recording settings use this lock and the shared availability messages.
  const lockFacts = { countdownActive: countdown.active, countdownStarting: countdown.starting, phase,
    pauseState: recordingPause.state, pausedSettingsAvailable: Boolean(pausedSettings) }
  const settingsLock = recordLockOf(lockFacts)
  const pausedSetupLock = portalChoiceBusy ? 'recording' : recordLockOf(lockFacts, 'source')
  const sourceLock = pausedSettings?.screenEnded || screenOffAtCut ? settingsLock : pausedSetupLock
  const cameraLock = pausedSettings && !pausedSettings.cameraChangeAllowed ? settingsLock : pausedSetupLock
  const cameraRead: CameraRead = doctorReadError ? 'failed' : ready === null ? 'checking' : 'read'
  const sceneControlsDisabled = countdown.active || countdown.starting || phase === 'finalizing'
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.repeat || shouldIgnoreGlobalShortcut(event)) return
      if (matchesFixedAction(event, 'recording.marker')) {
        if (phase !== 'recording') return
        event.preventDefault()
        addRecordingMarker()
      } else if (matchesFixedAction(event, 'recording.cameraVisible')) {
        if (cameraAvailability.state === 'absent') {
          event.preventDefault()
          setErr(availabilitySentence('record.camera'))
          return
        }
        if (phase !== 'idle') return
        event.preventDefault()
        // The same sentence the greyed camera switch shows (one condition, one sentence, every route).
        if (explainIfUnavailable('record-camera-toggle')) return
        if (rawCapture || !cameraCapability.supported || cameraCapability.devices.length === 0) {
          setNote(rawCapture ? 'Camera is unavailable in Raw mode.' : cameraCapability.detail)
          return
        }
        setStudioCameraEnabled(!studio.camera.enabled)
      } else if (matchesFixedAction(event, 'recording.cameraPosition')
        || matchesFixedAction(event, 'recording.cameraPositionReverse')) {
        if (cameraAvailability.state === 'absent') {
          event.preventDefault()
          setErr(availabilitySentence('record.camera'))
          return
        }
        if (explainIfUnavailable('record-camera-position')) { event.preventDefault(); return }
        if (sceneControlsDisabled || !studio.camera.enabled || rawCapture) return
        event.preventDefault()
        const reverse = matchesFixedAction(event, 'recording.cameraPositionReverse')
        const current = STUDIO_POSITIONS.indexOf(studio.camera.position)
        const next = (current + (reverse ? STUDIO_POSITIONS.length - 1 : 1)) % STUDIO_POSITIONS.length
        setStudioCameraPosition(STUDIO_POSITIONS[next])
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [addRecordingMarker, cameraAvailability.state, cameraCapability, phase, rawCapture, sceneControlsDisabled, setStudioCameraEnabled, setStudioCameraPosition, studio.camera.enabled, studio.camera.position])

  // The idle status poll tracks open windows and monitors. On WebKitGTK it
  // also refreshes camera and default microphone availability without opening
  // a browser media monitor. Stop the poll during capture and sound tests.
  useEffect(() => {
    if (busy || micTestRunning || audioProbeRunning) return
    const id = setInterval(() => { void probe() }, 3000)
    return () => clearInterval(id)
  }, [busy, micTestRunning, audioProbeRunning, probe])
  const refreshCaptureSetup = useCallback(async () => {
    setMicrophoneRefreshSequence((sequence) => sequence + 1)
    const refreshSequence = ++captureSetupRefreshSequenceRef.current
    activeCaptureSetupRefreshRef.current = refreshSequence
    setStartAllowed(null)
    try {
      const refreshed = await probe(refreshSequence)
      if (refreshSequence === captureSetupRefreshSequenceRef.current && !refreshed) {
        failedCaptureSetupRefreshRef.current = refreshSequence
        setStartAllowed(false)
      }
      return refreshed
    } catch (error) {
      if (refreshSequence === captureSetupRefreshSequenceRef.current) {
        failedCaptureSetupRefreshRef.current = refreshSequence
        setStartAllowed(false)
      }
      throw error
    } finally {
      if (activeCaptureSetupRefreshRef.current === refreshSequence) {
        activeCaptureSetupRefreshRef.current = null
      }
    }
  }, [probe])
  const displayPhase = countdown.active ? 'countdown' : countdown.starting ? 'starting' : phase
  const setupState = startAllowed === false ? 'attention'
    : ready === false ? 'pending'
      : ready === true && startAllowed === true ? 'ready'
        : 'unknown'
  const studioElapsed = phase === 'recording'
    ? fmtElapsed(elapsed)
    : countdown.active
      ? `${countdown.remaining}`
    : phase === 'finalizing'
      ? `${finalizeSec}s`
      : '0:00'
  const videoTimerControl = (
    <>
      <RecordingVideoTimerControl
        timer={sceneTimer}
        status={sceneTimerStatus}
        recording={phase === 'recording'}
        lock={settingsLock}
        pauseOn={false}
        liveSupported={sceneCapability.supported}
        onTimerChange={selectSceneTimer}
        onTimerControl={(action) => { void controlSceneTimer(action) }}
      />
      <RecordingSceneRecoveryStatus recovery={sceneRecovery} retrying={recoveryRetryRef.current} onRefresh={() => { void refreshSceneRecovery() }} />
    </>
  )
  const captureTimingControl = (
    <AvailabilityGroup id="record-timing" conditions={configLockConditions(settingsLock)} blocked="grey" linePlace="end">
      <RecordingCaptureLengthControl capMs={capMs} availability={captureLengthAnswer} onChange={setCapMs} />
      <RecordingCountdownControl value={countdown.seconds} lock={settingsLock} onValueChange={countdown.setSeconds} />
    </AvailabilityGroup>
  )
  const videoQualityControl = (
    <AvailabilityGroup id="record-quality" conditions={configLockConditions(settingsLock)} blocked="grey" linePlace="end">
      <RecordFrameRateControl value={fps} customValue={customFps} lock={settingsLock}
        onValueChange={setFps} onCustomValueChange={updateCustomFps} />
      <p className="rec__fps-status" data-cut-rec-cadence>
        {requestedCadenceLabel(captureCadence, fps)} · {probedAverageCadenceLabel(captureCadence)}
      </p>
      {qualityCapability ? (
        <RecordingQualityControl
          capability={qualityCapability} outputSize={outputSize} profile={profile}
          resolution={qualityResolution} cadence={captureCadence} lock={settingsLock}
          onOutputSizeChange={setOutputSize} onProfileChange={setProfile}
        />
      ) : <Notice tone="neutral" live="off" className="rec__source-note">Video quality choices are unavailable on this machine.</Notice>}
    </AvailabilityGroup>
  )
  const hasCaptureResult = Boolean(delivery.ownsResult && session.state.rawPath) || session.state.phase === 'recovery'
  const screenSourceLabel = sourceKind === 'window' ? 'Window' : sourceKind === 'region' ? 'Region' : 'Screen'
  const setupLayoutLabel = `${screenSourceLabel}${studio.camera.enabled && !rawCapture ? ' + camera' : ''}`
  const liveStreams = recordingPause.videoStreams
  const cameraOnly = liveStreams === 'camera'
  const microphoneState = recordingAudioMeters.meters?.microphone.state
  const microphoneRecording = microphoneState === 'live' || microphoneState === 'awaiting_samples' || microphoneState === 'stale'
  const recordingLayoutLabel = phase !== 'recording' ? setupLayoutLabel
    : cameraOnly ? 'Camera only'
      : liveStreams === 'screen_and_camera' ? `${screenSourceLabel} + camera`
        : liveStreams === 'screen' ? screenSourceLabel : 'Recording source'
  const editExtent = session.state.editExtent
  const recordedDurationMs = editExtent ? editExtent.durationMs : probedRecordingDurationMs(session.state.cadence)
  const resultDuration = recordedDurationMs === null ? null : fmtElapsed(Math.round(recordedDurationMs / 1000))
  const screenDuration = editExtent?.screenMs == null ? null : fmtElapsed(Math.round(editExtent.screenMs / 1000))
  return (
    <section
      ref={panelRef}
      className="rec"
      data-cut-panel="record"
      data-cut-rec-region-available={region.capability.available ? 'true' : 'false'}
      data-cut-rec-region-recording={sourceKind === 'region' && phase === 'recording' ? 'true' : undefined}
      data-cut-record-mode={rawCapture ? 'quick' : 'studio'}
      data-cut-record-phase={displayPhase}
      data-cut-rec-settings-unlocked={pausedSettings ? 'true' : undefined}
      data-cut-rec-result-view={hasCaptureResult ? 'true' : 'false'}
      data-cut-rec-start-admission={startAdmissionUnknown ? 'unknown' : 'none'}
      data-cut-record-hotkey-scope={recordHotkeyCapability?.scope ?? 'unknown'}
      data-cut-rec-scene-recovery-state={sceneRecovery.state}
    >
      <header className="rec__head">
        <div className="rec__head-copy">
          <h1>Recording Studio</h1>
          <p className="rec__sub">
            {rawCapture ? 'Choose what to capture, check sound, then start a raw take.' : 'Choose what to capture, check sound, then start.'}
          </p>
        </div>
        <RecordingReadinessSummary videoEncoder={videoEncoder} cards={cards} ready={ready} startAllowed={startAllowed} screenCheck={screenCheck} hostOs={hostOs} onCheck={() => { void refreshCaptureSetup() }} />
      </header>
      {clockWarning && <Notice tone="warning" className="rec__source-note">{clockWarning}</Notice>}
      {doctorReadError && <Notice tone="error" className="rec__source-note" data-cut-rec-doctor-error>
        Could not check capture setup. Refresh sources to try again.
      </Notice>}

      {(
        <>
          <div className="rec__body">
          <div className="rec__studio" data-cut-rec-studio>
            <div className="rec__preview-column">
            {hasCaptureResult ? (
              <RecordingResultPanel
                outcome={session.state.phase === 'done' ? 'saved' : session.state.phase === 'finalizing' ? 'processing' : session.state.phase === 'recovery' ? 'recovery' : 'partial'}
                raw={session.state.raw}
                message={session.state.message}
                duration={resultDuration}
                shorterScreenDuration={screenDuration !== resultDuration ? screenDuration : null}
                rawSaved={Boolean(session.state.rawPath)}
                polishedClipSaved={Boolean(session.state.clipId)}
                standaloneSaved={session.state.standalone && session.state.phase === 'done'}
                hasMic={session.state.rawHasMic}
                hasSystem={session.state.rawHasSystem}
                streams={session.state.rawStreams}
                inputHook={session.state.inputHook}
                cursorCorrelation={session.state.cursorCorrelation}
                cadence={probedAverageCadenceLabel(session.state.cadence)}
                quality={qualityResolution}
                hotkeyScope={recordHotkeyScopeLabel(recordHotkeyCapability)}
                exportFormat={exportFmt}
                exportRunning={exportRunning}
                exportCancelable={exportCancelable}
                exportBlocked={exportBlocked}
                rawCopyRunning={rawCopy.running}
                rawCopyCancelable={rawCopy.cancelable}
                exportNote={exportNote}
                rawCopyNote={rawCopy.note}
                recoveryAction={session.state.recoveryAction}
                onFormat={setExportFmt}
                onExport={() => { void exportClip() }}
                onCancelExport={() => { void cancelExport() }}
                onSaveRawCopy={() => { void rawCopy.saveCopy() }}
                onCancelRawCopy={() => { void rawCopy.cancelCopy() }}
                onAddRawToTimeline={() => { void addRawToTimeline() }}
                onOpenEdit={onOpenEdit}
                onNewRecording={session.reset}
                onOpenOutputSettings={onOpenOutputSettings}
                onRecovery={() => { void (session.state.recoveryAction === 'retry_stop' ? session.stop() : session.refreshStopStatus()) }}
              />
            ) : (
              <>
            {session.state.captureId && <RecordingInputHookWarning input={session.state.inputHook} saved={false} />}
            <StudioPreview
              studio={studio}
              phase={displayPhase}
              activeCaptureId={phase === 'recording' ? session.state.captureId : null}
              pauseState={recordingPause.state}
              cameraOnly={cameraOnly}
              microphoneRecording={microphoneRecording}
              regionSize={sourceKind === 'region' ? region.selection?.rect ?? region.activeArea?.rect ?? null : null}
              portalCrop={usesPortalRegion ? portalRegion.croppedPreview : null}
              elapsed={studioElapsed}
              sceneName={recordingLayoutLabel}
              sceneState={sceneStatus.state}
              sourcePreview={sourcePreview.presentation}
              sourcePreviewConditions={{ 'record.exit-starting': settingsLock === 'starting' || settingsLock === 'countdown', 'record.source-none': sourceMissing }}
              sourcePreviewBusy={sourcePreview.busy}
              onSourcePreviewStart={sourcePreview.presentation.available ? () => { void sourcePreview.start() } : undefined}
              actions={{
                cameraCapability,
                rawCapture,
                lock: cameraLock,
                pauseOn: false,
                onCameraEnabled: setStudioCameraEnabled,
                onCameraPosition: setStudioCameraPosition,
                onCameraShape: setStudioCameraShape,
                cameraDeviceId,
                onCameraReset: resetStudioCamera,
                onBackground: setStudioBackground,
              }}
            />
            <div className="rec__preview-tools" data-cut-rec-preview-tools>
              <h2>Preview and rehearsal</h2>
              <RecordingSourcePreview
                preview={sourcePreview.presentation}
                status={sourcePreview.status}
                target={sourcePreview.target}
                statusError={sourcePreview.statusError}
                lock={settingsLock}
                busy={sourcePreview.busy}
                onPause={() => { void sourcePreview.pause() }}
                onResume={() => { void sourcePreview.resume() }}
                onHide={() => { void sourcePreview.hide() }}
                onStop={() => { void sourcePreview.stop() }}
              />
              <RecordingRehearsal
                conditions={rehearseConditions(startFacts)}
                sourceKind={sourceKind}
                fps={fps}
                monitor={monitors.length >= 2 ? monitorIdx : null}
                monitorId={monitorIdx === null ? null : monitors.find((monitor) => monitor.index === monitorIdx)?.id ?? null}
                windowId={windowTargetId}
                onRefresh={refreshCaptureSetup}
              />
            </div>
              </>
            )}
            </div>
            {pausedSettings && !pausedSettings.cameraChangeAllowed && (
              <Notice tone="neutral" live="off" data-cut-rec-camera-paused-unavailable>
                Only a camera that is still part of this take can change. Start another recording to add a camera.
              </Notice>
            )}
            <StudioControls
              cameraSeparate={pausedSettings?.cameraPresentation ? pausedSettings.cameraPresentation === 'separate' : cameraSeparate}
              cameraPresentationFixed={pausedSettings?.screenEnded}
              onCameraSeparate={(separate) => {
                setCameraSeparate(separate)
                stagePausedCamera(studio.camera, cameraDeviceId, separate)
              }}
              videoTimerControl={videoTimerControl}
              captureTimingControl={captureTimingControl}
              videoQualityControl={videoQualityControl}
              studio={studio}
              onBackground={setStudioBackground}
              cameraCapability={cameraCapability}
              cameraDeviceId={cameraDeviceId}
              configurationDisabled={busy}
              liveAdjustDisabled={sceneControlsDisabled}
              lock={settingsLock}
              cameraLock={cameraLock}
              cameraRead={cameraRead}
              pauseOn={false}
              onRefreshSources={() => { void refreshCaptureSetup() }}
              onChoosePolished={() => setRawCapture(false)}
              onStopRecording={stop}
              onCancelCountdown={countdown.cancel}
              rawCapture={rawCapture}
              onCameraEnabled={setStudioCameraEnabled}
              onCameraDevice={(deviceId) => {
                setCameraDeviceId(deviceId)
                stagePausedCamera(studio.camera, deviceId, cameraSeparate)
              }}
              onCameraPosition={setStudioCameraPosition}
              onCameraShape={setStudioCameraShape}
              onCameraSize={setStudioCameraSize}
              onCameraReset={resetStudioCamera}
            />

          {/* Screen and sound retain the only source and audio selectors. */}
          <aside className="rec__settings" data-cut-rec-settings data-cut-rec-quality-supported={Boolean(qualityCapability)}>
            <div className="rec__settings-head">
              <div>
                <span className="rec__eyebrow">Capture setup</span>
                <h2 className="rec__settings-title">1 · Screen and sound</h2>
              </div>
              <span className="rec__settings-state" data-cut-rec-setup-state={setupState}>
                {setupState === 'attention' ? 'Check setup'
                  : setupState === 'pending' ? (windowCaptureSupported === true ? 'Choose a screen or window to record' : 'Choose a screen to record')
                    : setupState === 'ready' ? 'Ready to configure'
                      : 'Checking setup'}
              </span>
            </div>
            <div className="rec__settings-primary">
              <AvailabilityGroup id="record-setup" conditions={configLockConditions(pausedSetupLock)} blocked="grey" linePlace="end">
              {pausedSettings?.cameraOnlyAvailable && (
                <Switch
                  label="Record screen after resume"
                  data-cut-action="record-paused-screen"
                  checked={!screenOffAtCut}
                  availability={portalChoiceBusy
                    ? { state: 'not-now', rule: 'operation.running', reason: 'Finish the system sharing choice first.' }
                    : { state: 'ready' }}
                  onChange={(event) => setScreenOffAtCut(!event.target.checked)}
                />
              )}
              <RecordingSourceSetup
                selection={{ sourceKind, monitors, monitorIdx, windows, windowTargetId, selectedWindowMissing, portalChoiceKind }}
                lock={sourceLock}
                pauseEnabled={false}
                onRefreshStatus={() => { void probe() }}
                windowCaptureSupported={windowCaptureSupported === true || portalChoiceKind === 'window'}
                regionCapability={region.capability}
                onRefresh={pausedSettings ? () => probe() : refreshCaptureSetup}
                onSourceKindChange={(next) => {
                  setPortalChoiceKind(null)
                  session.clearTransientRegionDraft()
                  setSourceKind(next)
                  if (next === 'window' && windowTargetId) stagePausedSettings({ source: { kind: 'window', window: windowTargetId } }, false)
                  else if (next === 'display' && monitorTargetId) stagePausedSettings({ source: { kind: 'display', monitor_id: monitorTargetId } }, false)
                  else stagePausedSettings({}, true)
                }}
                onMonitorChange={(index) => {
                  setPortalChoiceKind(null)
                  setMonitorIdx(index)
                  const id = monitors.find((monitor) => monitor.index === index)?.id ?? null
                  setMonitorTargetId(id)
                  stagePausedSettings(id ? { source: { kind: 'display', monitor_id: id } } : {}, !id)
                }}
                onWindowChange={(id) => {
                  setPortalChoiceKind(null)
                  setWindowTargetId(id)
                  stagePausedSettings(id ? { source: { kind: 'window', window: id } } : {}, !id)
                }}
              />
              {pausedSettings?.portalChoiceAvailable && !pausedSettings.screenEnded && !screenOffAtCut && (
                <div className="rec__source-portal-actions" data-cut-rec-paused-portal-choices>
                  <Button size="sm" variant="secondary" busy={portalChoiceBusy}
                    availability={portalChoiceBusy ? { state: 'not-now', rule: 'operation.running', reason: 'Finish the system sharing choice first.' } : { state: 'ready' }}
                    data-cut-action="record-paused-portal-display" onClick={() => { void choosePausedPortalSource('display') }}>
                    Choose shared display
                  </Button>
                  <Button size="sm" variant="secondary" busy={portalChoiceBusy}
                    availability={portalChoiceBusy ? { state: 'not-now', rule: 'operation.running', reason: 'Finish the system sharing choice first.' } : { state: 'ready' }}
                    data-cut-action="record-paused-portal-window" onClick={() => { void choosePausedPortalSource('window') }}>
                    Choose shared window
                  </Button>
                </div>
              )}
              {sourceKind === 'region' && <RecordingRegionControl region={region} lock={sourceLock} paused={Boolean(pausedSettings)} />}
              <MicInputControl
                polledBlock={polledBlock}
                refreshSequence={microphoneRefreshSequence}
                audio={audio}
                lock={pausedSetupLock}
                pausedChoice={pausedSettings ? {
                  value: pausedMicDevice,
                  onChange: (device) => {
                    setPausedMicDevice(device)
                    stagePausedSettings({ microphone: { enabled: audio, device } })
                  },
                } : undefined}
                otherTestRunning={audioProbeRunning}
                onStopRecording={stop}
                idle={phase === 'idle'}
                onAudioChange={(enabled) => {
                  setAudio(enabled)
                  stagePausedSettings({ microphone: { enabled, ...(pausedMicDevice ? { device: pausedMicDevice } : {}) } })
                }}
                onTestingChange={setMicTestRunning}
              />
              <div data-cut-rec-system-audio-toggle>
                <Switch
                  className="rec__toggle rec__toggle--system"
                  data-cut-action="record-system-audio"
                  data-cut-rec-system-audio-toggle-input
                  label="Computer sound"
                  tooltip="Record sound from games and other apps on a separate track from the microphone."
                  checked={systemAudio}
                  availability={systemAudioAnswer}
                  onChange={(e) => {
                    setSystemAudio(e.target.checked)
                    stagePausedSettings({ system_audio: e.target.checked })
                  }}
                />
              </div>
              <SystemAudioProbeControl lock={settingsLock} otherTestRunning={micTestRunning} onRunningChange={setAudioProbeRunning} hostOs={hostOs} />
              </AvailabilityGroup>
              <AvailabilityGroup id="record-mode-setup" conditions={configLockConditions(settingsLock)} blocked="grey" linePlace="end">
              {/* MODE: polished clip in Edit (record, then a polished clip on the timeline) vs a raw MP4
                  (the recording exactly as captured, no auto-edit, no polish). The same source, length,
                  frame rate, microphone and system-audio options apply to BOTH modes. */}
              <div className="rec__field rec__field--mode">
                <span className="rec__label">Mode</span>
                <Segmented
                  label="Recording mode"
                  variant="wrap"
                  mode="toggle"
                  value={rawCapture ? 'raw' : standalonePolish ? 'standalone' : 'auto'}
                  onChange={(mode) => {
                    if (mode !== 'raw') { setRawCapture(false); setStandalonePolish(mode === 'standalone'); return }
                    setRawCapture(true)
                    setStandalonePolish(false)
                    if (phase === 'idle' || phase === 'error' || phase === 'done') void selectScene('screen')
                  }}
                  options={[
                    { value: 'auto', label: 'Polished clip in Edit', availability: modeAutoAnswer,
                      tooltip: 'Record → an auto-edited, polished clip on the timeline (zoom-to-cursor, framing).',
                      props: { 'data-cut-action': 'record-mode-auto', 'data-cut-rec-mode': 'auto' } },
                    { value: 'standalone', label: 'Polished MP4 file', availability: modeAutoAnswer,
                      tooltip: 'Save the auto-edited recording as an MP4 without adding it to this project.',
                      props: { 'data-cut-rec-mode': 'standalone' } },
                    { value: 'raw', label: 'Raw MP4 file', availability: modeRawAnswer,
                      tooltip: 'Raw capture — save the recording exactly as captured (your sound sources included), with no auto-edit or polish.',
                      props: { 'data-cut-action': 'record-mode-raw', 'data-cut-rec-mode': 'raw' } },
                  ]}
                />
                <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-mode-note>
                  {rawCapture
                    ? 'Save the unchanged MP4 immediately in the default export folder.'
                    : standalonePolish
                      ? 'Save the unchanged MP4 and a polished MP4 in the default export folder. Keep the current edit as it is.'
                    : 'Save the unchanged MP4, then add a polished editable clip to this project.'}
                </Notice>
                <div data-cut-rec-keys-toggle>
                  <Switch
                    className="rec__toggle rec__toggle--keys"
                    data-cut-action="record-keys"
                    data-cut-rec-keys-toggle-input
                    label="Show keystrokes"
                    tooltip="Keystrokes can reveal passwords — off by default"
                    checked={rawCapture ? false : keys}
                    availability={keysAnswer}
                    onNext={rawCapture ? () => setRawCapture(false) : undefined}
                    onChange={(event) => setKeys(event.target.checked)}
                  />
                </div>
              </div>
              </AvailabilityGroup>
            </div>

          </aside>
          </div>
        </div>

        {/* Transport / HUD. It is deliberately a sibling of the scrollable setup
            workspace: capture controls reserve footer space instead of covering
            rehearsal, scene, or recovery controls while the body scrolls. */}
        <div className="rec__transport" data-cut-studio-result={displayPhase} data-cut-rec-primary-transport>
            {countdown.active ? (
              <div className="rec__hud rec__hud--countdown" data-cut-rec-countdown-transport>
                Starting in {countdown.remaining}… Press Escape to cancel.
              </div>
            ) : countdown.starting ? (
              <div className="rec__hud rec__hud--countdown" data-cut-rec-starting-transport aria-live="polite">
                Starting recording…
              </div>
            ) : phase === 'recording' ? (
              <>
                <RecordingLiveControls
                  elapsed={capMs !== null ? `${remaining}s left` : fmtElapsed(elapsed)}
                  sceneName={recordingLayoutLabel}
                  audioMeters={<RecordingAudioMeters {...recordingAudioMeters} />}
                  captureSafety={(
                    <RecordingCaptureSafetyStatus
                      sourceLifecycle={recordingAudioMeters.sourceLifecycle}
                      controllerPlacement={recordingAudioMeters.controllerPlacement}
                    />
                  )}
                  recoveryControls={null}
                  pauseCapability={recordingPause.capability}
                  pauseEnabled={recordingPause.activeEnabled}
                  pauseState={recordingPause.state}
                  pauseMessage={recordingPause.message}
                  pauseAvailability={portalChoiceBusy ? { state: 'not-now', rule: 'operation.running', reason: 'Finish the system sharing choice first.' } : undefined}
                  markerPending={markerPending}
                  markerConfirmation={markerConfirmation}
                  stopRetry={stopRetryRequired}
                  onMarker={addRecordingMarker}
                  onPauseControl={() => runPauseControl(screenOffAtCut ? 'camera_only' : undefined)}
                  onStop={stop}
                />
                {recordingAudioMeters.cameraNotice && (
                  <Notice tone="warning" className="rec__hint" data-cut-rec-camera-notice>
                    {recordingAudioMeters.cameraNotice}
                  </Notice>
                )}
              </>
            ) : phase === 'finalizing' ? (
              <div className="rec__hud rec__hud--finalize" data-cut-rec-finalizing data-cut-rec-finalize-sec={finalizeSec}>
                {note || 'finalizing…'}{finalizeSec > 0 ? ` (${finalizeSec}s)` : ''}
              </div>
            ) : !hasCaptureResult ? (
              <Button
                variant="record"
                data-cut-action="record-start"
                availability={startAnswer}
                reasonPlace="inline"
                aria-describedby={startAdmissionUnknown ? 'cut-rec-start-admission' : undefined}
                onClick={countdown.requestStart}
              >
                Start recording ({SHORTCUT_LABEL})
              </Button>
            ) : null}
            {!hasCaptureResult && <RecordHotkeyNotice capability={recordHotkeyCapability} />}
            {!hasCaptureResult && <RecordHotkeyControl capability={recordHotkeyCapability} onCapability={setRecordHotkeyCapability} />}
            {!hasCaptureResult && (err || startAdmissionUnknown) && (
              <Notice
                tone="error"
                live="assertive"
                id={startAdmissionUnknown ? 'cut-rec-start-admission' : undefined}
                className="rec__err"
                data-cut-rec-error
                data-cut-rec-start-admission-error={startAdmissionUnknown ? 'unknown' : undefined}
              >
                {startAdmissionUnknown ? UNKNOWN_START_ADMISSION : err}
              </Notice>
            )}
            {phase === 'recording' && (
              <Notice tone="neutral" live="off" className="rec__hint">
                {capMs !== null
                  ? `Stops automatically at the limit, or press Stop / ${SHORTCUT_LABEL} any time.`
                  : `Recording until you stop — press Stop or ${SHORTCUT_LABEL}.`}
                {' '}{recordHotkeyCapability?.scope === 'global'
                  ? SHORTCUT_LABEL + ' works globally — even when another app is focused.'
                  : SHORTCUT_LABEL + ' works while ShellX Cut is focused.'}
                {' '}Your system may ask you to allow screen recording when you start.
              </Notice>
            )}
          </div>
        </>
      )}
      {usesPortalRegion && portalRegion.reviewOpen && <LinuxRegionPicker
        frame={portalRegion.frame} currentGeometryId={portalRegion.currentGeometryId} currentGeneration={portalRegion.currentGeneration}
        onConfirm={portalRegion.confirm} onCancel={portalRegion.cancel} />}
      {!usesPortalRegion && nativeRegion.reviewOpen && nativeRegion.selection && (
        <RegionPickerOverlay key={nativeRegion.selection.selectionId} selection={nativeRegion.selection}
          preview={sourcePreview.presentation} previewError={sourcePreview.statusError}
          busy={region.busy} expiresIn={region.expiresIn} onCancel={region.cancel}
          onConfirm={nativeRegion.confirm} onAdjust={nativeRegion.adjust} />
      )}
      {phase === 'recording' && recordingPause.state === 'paused' && recordingPause.question && (
        <RecordingResumeQuestion
          question={recordingPause.question}
          onChooseSource={chooseResumeSource}
          onCameraOnly={() => runPauseControl('camera_only')}
          onStop={() => { recordingPause.dismissQuestion(); stop() }}
          onDismiss={recordingPause.dismissQuestion}
        />
      )}
      {countdown.active && (
        <RecordingCountdownOverlay
          remaining={countdown.remaining}
          onCancel={countdown.cancel}
          onToggle={toggle}
        />
      )}
    </section>
  )
}

export function RecordingSceneRecoveryStatus({ recovery, retrying, onRefresh }: { recovery: { state: string; message: string }; retrying: boolean; onRefresh: () => void }) {
  if (recovery.state !== 'error' && !(recovery.state === 'checking' && retrying)) return null
  const checking = recovery.state === 'checking'
  return <div className="rec__field" data-cut-rec-scene-recovery="error" role="status" aria-busy={checking || undefined}><p>{recordingNotice(recovery.message)}</p><Button size="sm" busy={checking} data-cut-action="record-scene-recovery-refresh" onClick={onRefresh}>Check recording state</Button></div>
}
