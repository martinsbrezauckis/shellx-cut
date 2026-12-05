import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { callVerb } from '../../lib/client'
import type {
  ScreenRecordSourcePreviewCapability,
  ScreenRecordSourcePreviewFrame,
  ScreenRecordSourcePreviewStatus,
} from '../../lib/clientResults'
import type { MonitorInfo, WindowInfo } from './RecordingSourceControl'
import type { RecordingSourceKind } from './regionPickerModel'
import type { LinuxPortalFrame } from './LinuxRegionPickerModel'
import {
  recordingSourcePreviewCapability,
  recordingSourcePreviewPresentation,
  recordingSourcePreviewSelectionKey,
  recordingSourcePreviewTarget,
  type RecordingSourcePreviewPresentation,
  type RegionPreviewSelection,
} from './recordingNativeSourcePreview'
import {
  recordingSourcePreviewControlArgs,
  recordingSourcePreviewGeneration,
  recordingSourcePreviewLease,
  recordingSourcePreviewLeaseNonce,
} from './recordingSourcePreviewLease'
import {
  INITIAL_SOURCE_PREVIEW_STATUS,
  isSourcePreviewPolling,
  reconcileFailedSourcePreviewStart,
  sourcePreviewError,
  useRecordingSourcePreviewLifecycleAction,
} from './recordingSourcePreviewLifecycle'
import { useRecordingSourcePreviewPoller } from './useRecordingSourcePreviewPoller'
import { usePortalPreviewHandoff } from './recordingPortalHandoff'

interface SourcePreviewInput {
  sourceKind: RecordingSourceKind
  monitors: readonly MonitorInfo[]
  monitorIdx: number | null
  windows: readonly WindowInfo[]
  windowTargetId: string | null
  recording: boolean
  pausedCaptureId?: string | null
  nativeRegionReviewOpen?: boolean
  region?: RegionPreviewSelection | null
}

/**
 * Owns one process-local native preview lease. Polling is bounded and late
 * responses are rejected by both command and source/session generations.
 */
export function useRecordingSourcePreview({
  sourceKind,
  monitors,
  monitorIdx,
  windows,
  windowTargetId,
  recording,
  pausedCaptureId = null,
  nativeRegionReviewOpen = false,
  region = null,
}: SourcePreviewInput) {
  const [capability, setCapability] = useState<ScreenRecordSourcePreviewCapability | null>(null)
  const [status, setStatus] = useState<ScreenRecordSourcePreviewStatus>(INITIAL_SOURCE_PREVIEW_STATUS)
  const [frame, setFrame] = useState<ScreenRecordSourcePreviewFrame | null>(null)
  const [portalFrame, setPortalFrame] = useState<LinuxPortalFrame | null>(null)
  const [statusError, setStatusError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const mountedRef = useRef(false)
  const commandEpochRef = useRef(0)
  const activeSourceKeyRef = useRef<string | null>(null)
  const activeGenerationRef = useRef<number | null>(null)
  const activeLeaseNonceRef = useRef<string | null>(null)
  const startingSourceKeyRef = useRef<string | null>(null)
  const automaticRegionRef = useRef<string | null>(null)
  const recordingRef = useRef(recording)
  recordingRef.current = recording
  const pausedRegionRef = useRef<string | null>(null)
  const previewCaptureIdRef = useRef<string | null>(null)

  const target = useMemo(
    () => recordingSourcePreviewTarget(capability, sourceKind, monitors, monitorIdx, windows, windowTargetId, region),
    [capability, monitorIdx, monitors, sourceKind, windowTargetId, windows, region],
  )
  const targetKey = target ? target.regionSelection ? 'portal-region' : recordingSourcePreviewSelectionKey(target.source) : null
  const pausedRegion = recording && pausedCaptureId && sourceKind === 'region'
    && (target?.source.kind === 'region' || target?.regionSelection) ? pausedCaptureId : null
  pausedRegionRef.current = pausedRegion
  const targetKeyRef = useRef<string | null>(targetKey)
  targetKeyRef.current = targetKey
  const ownershipRefs = useMemo(() => ({
    mounted: mountedRef,
    commandEpoch: commandEpochRef,
    activeSourceKey: activeSourceKeyRef,
    activeGeneration: activeGenerationRef,
    activeLeaseNonce: activeLeaseNonceRef,
    startingSourceKey: startingSourceKeyRef,
  }), [])
  // A new selector value or record admission hides an old frame in the render
  // before its release effect runs, so a prior source cannot flash as current.
  const visibleFrame = (!recording || (pausedRegion && nativeRegionReviewOpen))
    && activeSourceKeyRef.current === targetKey ? frame : null
  const presentation: RecordingSourcePreviewPresentation = recordingSourcePreviewPresentation(capability, status, visibleFrame)

  const forgetReleasedSource = useCallback((nextStatus: ScreenRecordSourcePreviewStatus) => {
    const lease = recordingSourcePreviewLease(activeSourceKeyRef.current, nextStatus)
    activeSourceKeyRef.current = lease?.sourceKey ?? null
    activeGenerationRef.current = lease?.generation ?? null
    activeLeaseNonceRef.current = lease?.leaseNonce ?? null
  }, [])

  const { cancelPolling, invalidatePoll, startPolling } = useRecordingSourcePreviewPoller({
    refs: ownershipRefs,
    forgetReleasedSource,
    setFrame,
    setPortalFrame,
    setStatus,
    setStatusError,
  })
  const runLifecycleAction = useRecordingSourcePreviewLifecycleAction({
    refs: ownershipRefs,
    forgetReleasedSource,
    invalidatePoll,
    startPolling,
    setBusy,
    setFrame,
    setStatus,
    setStatusError,
  })
  const clearPortalFrame = useCallback(() => { setFrame(null); setPortalFrame(null); setStatus(INITIAL_SOURCE_PREVIEW_STATUS) }, [])
  const portalReleaseFailed = useCallback(() => { setStatusError('The area preview could not be released. Choose the area again or reopen Cut.') }, [])
  const { handoff: portalHandoff, begin: beginPortalRegionHandoff, abort: abortPortalRegionHandoff } = usePortalPreviewHandoff(ownershipRefs, invalidatePoll, clearPortalFrame, portalReleaseFailed)

  useEffect(() => {
    mountedRef.current = true
    let stale = false
    void callVerb('screen_record.preview_capability', {}).then((response) => {
      if (stale || !mountedRef.current) return
      if (!response.ok || !response.result) {
        setCapability(recordingSourcePreviewCapability(undefined))
        setStatusError(sourcePreviewError(response.error, 'Native source-preview availability could not be read'))
        return
      }
      setCapability(recordingSourcePreviewCapability(response.result))
    }).catch((error) => {
      if (!stale && mountedRef.current) {
        setCapability(recordingSourcePreviewCapability(undefined))
        setStatusError(sourcePreviewError(error, 'Native source-preview availability could not be read'))
      }
    })
    return () => {
      stale = true
      mountedRef.current = false
      commandEpochRef.current += 1
      cancelPolling()
      if (portalHandoff.current.pending) return
      const hadPreview = activeSourceKeyRef.current !== null || startingSourceKeyRef.current !== null
      const activeGeneration = activeGenerationRef.current
      const activeLeaseNonce = activeLeaseNonceRef.current
      activeSourceKeyRef.current = null
      activeGenerationRef.current = null
      activeLeaseNonceRef.current = null
      startingSourceKeyRef.current = null
      const controlArgs = recordingSourcePreviewControlArgs(activeGeneration, activeLeaseNonce)
      if (hadPreview && controlArgs) {
        void callVerb('screen_record.preview_stop', controlArgs)
      }
    }
  }, [cancelPolling])

  const stop = useCallback(() => {
    if (portalHandoff.current.pending) return
    if (activeSourceKeyRef.current === null && startingSourceKeyRef.current === null) return
    setPortalFrame(null)
    if (activeGenerationRef.current === null || activeLeaseNonceRef.current === null) {
      // An in-flight start has no issued generation yet. Invalidate its local
      // ownership; its successful stale response will release only the
      // generation it returns, never a later preview.
      commandEpochRef.current += 1
      activeSourceKeyRef.current = null
      activeGenerationRef.current = null
      activeLeaseNonceRef.current = null
      startingSourceKeyRef.current = null
      invalidatePoll()
      setFrame(null)
      setPortalFrame(null)
      setBusy(false)
      return
    }
    return runLifecycleAction('stop')
  }, [invalidatePoll, runLifecycleAction])

  const hide = useCallback(() => {
    if (portalHandoff.current.pending) return
    if (activeSourceKeyRef.current === null && startingSourceKeyRef.current === null) return
    setPortalFrame(null)
    return runLifecycleAction('hide')
  }, [runLifecycleAction])
  const pause = useCallback(() => {
    if (portalHandoff.current.pending) return
    setPortalFrame(null)
    return runLifecycleAction('pause')
  }, [runLifecycleAction])
  const resume = useCallback(() => {
    if (portalHandoff.current.pending) return
    setPortalFrame(null)
    return runLifecycleAction('resume')
  }, [runLifecycleAction])

  const reconcileFailedStart = useCallback(
    (command: number) => reconcileFailedSourcePreviewStart({
      refs: ownershipRefs,
      invalidatePoll,
      setFrame,
      setStatus,
    }, command),
    [invalidatePoll, ownershipRefs],
  )

  const start = useCallback(async () => {
    if (portalHandoff.current.pending) return
    if (recordingRef.current && !pausedRegionRef.current) {
      setStatusError('Native source preview cannot start while this recording owns capture devices.')
      return
    }
    if (!capability || capability.state !== 'available' || !target || !targetKey) {
      setStatusError('Choose a current source after native source-preview support is confirmed.')
      return
    }
    const command = ++commandEpochRef.current
    const requestedPausedCaptureId = pausedRegionRef.current
    invalidatePoll()
    startingSourceKeyRef.current = targetKey
    previewCaptureIdRef.current = requestedPausedCaptureId
    setBusy(true)
    setFrame(null)
    setPortalFrame(null)
    setStatusError(null)
    try {
      const response = await callVerb('screen_record.preview_start', {
        source: target.source, ...(target.regionSelection ? { region_selection: true } : {}),
        ...(requestedPausedCaptureId ? { paused_capture_id: requestedPausedCaptureId } : {}),
      })
      const staleStart = !mountedRef.current
        || command !== commandEpochRef.current
        || targetKeyRef.current !== targetKey
        || previewCaptureIdRef.current !== requestedPausedCaptureId
        || pausedRegionRef.current !== requestedPausedCaptureId
        || (recordingRef.current && !pausedRegionRef.current)
      if (staleStart) {
        if (startingSourceKeyRef.current === targetKey) startingSourceKeyRef.current = null
        const staleGeneration = response.ok && response.result
          ? recordingSourcePreviewGeneration(response.result.status)
          : null
        const staleLeaseNonce = response.ok && response.result
          ? recordingSourcePreviewLeaseNonce(response.result.status)
          : null
        const controlArgs = recordingSourcePreviewControlArgs(staleGeneration, staleLeaseNonce)
        if (controlArgs) {
          void callVerb('screen_record.preview_stop', controlArgs)
        }
        return
      }
      if (!response.ok || !response.result) {
        startingSourceKeyRef.current = null
        setStatusError(sourcePreviewError(response.error, 'Could not start native source preview'))
        await reconcileFailedStart(command)
        return
      }
      const nextStatus = response.result.status
      const lease = recordingSourcePreviewLease(targetKey, nextStatus)
      startingSourceKeyRef.current = null
      if (!isSourcePreviewPolling(nextStatus) || lease === null) {
        activeSourceKeyRef.current = null
        activeGenerationRef.current = null
        activeLeaseNonceRef.current = null
        setStatus(nextStatus)
        setStatusError('Native source preview did not return an active lease.')
        return
      }
      activeSourceKeyRef.current = lease.sourceKey
      activeGenerationRef.current = lease.generation
      activeLeaseNonceRef.current = lease.leaseNonce
      setStatus(nextStatus)
      if (isSourcePreviewPolling(nextStatus)) startPolling(targetKey)
    } catch (error) {
      if (mountedRef.current && command === commandEpochRef.current) {
        startingSourceKeyRef.current = null
        setStatusError(sourcePreviewError(error, 'Could not start native source preview'))
        await reconcileFailedStart(command)
      }
    } finally {
      if (mountedRef.current && command === commandEpochRef.current) setBusy(false)
    }
  }, [capability, invalidatePoll, reconcileFailedStart, startPolling, target, targetKey])

  useEffect(() => {
    const owned = activeSourceKeyRef.current ?? startingSourceKeyRef.current
    const automatic = sourceKind === 'region' && target?.source.kind === 'region' && targetKey !== null
      && (!recording || (pausedRegion && nativeRegionReviewOpen))
      && automaticRegionRef.current !== targetKey
    if (!targetKey) automaticRegionRef.current = null
    if (automatic) {
      automaticRegionRef.current = targetKey
      void (async () => {
        await stop()
        if (targetKeyRef.current === targetKey) await start()
      })()
    } else if (owned !== null && owned !== targetKey) void stop()
  }, [stop, start, target, targetKey, sourceKind, recording, pausedRegion, nativeRegionReviewOpen])

  /** Handoff the exact live Portal grant to normal Start, without releasing it. */
  const transferPortalRegion = useCallback(() => {
    portalHandoff.current.finish()
    if (activeSourceKeyRef.current !== 'portal-region') return false
    commandEpochRef.current += 1
    invalidatePoll()
    activeSourceKeyRef.current = null
    activeGenerationRef.current = null
    activeLeaseNonceRef.current = null
    startingSourceKeyRef.current = null
    setFrame(null)
    setPortalFrame(null)
    return true
  }, [invalidatePoll])
  const startPortalRegion = useCallback(() => target?.regionSelection ? start() : Promise.resolve(), [target, start])

  useEffect(() => {
    if (recording && previewCaptureIdRef.current !== pausedRegion
      && (activeSourceKeyRef.current !== null || startingSourceKeyRef.current !== null)) void stop()
  }, [recording, pausedRegion, stop])

  useEffect(() => {
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden') void hide()
    }
    document.addEventListener('visibilitychange', onVisibilityChange)
    return () => document.removeEventListener('visibilitychange', onVisibilityChange)
  }, [hide])

  return {
    capability,
    status,
    frame,
    portalFrame: activeSourceKeyRef.current === 'portal-region' ? portalFrame : null,
    portalLease: activeSourceKeyRef.current === 'portal-region'
      ? recordingSourcePreviewControlArgs(activeGenerationRef.current, activeLeaseNonceRef.current) : null,
    presentation,
    target,
    statusError,
    busy,
    start,
    startPortalRegion,
    beginPortalRegionHandoff,
    abortPortalRegionHandoff,
    transferPortalRegion,
    pause,
    resume,
    hide,
    stop,
  }
}
