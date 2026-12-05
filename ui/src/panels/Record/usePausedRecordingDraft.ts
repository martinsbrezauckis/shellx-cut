import { useCallback, useLayoutEffect, useRef } from 'react'
import type { RecordingPauseState, RecordingPausedSettingsAccess } from './recordingPause'
import type { RecordingPausedSettingsPatch, RecordingResumeMode, RecordingResumeRequest } from './recordingResumeSettings'

interface PausedDraft {
  revision: number
  patch: RecordingPausedSettingsPatch
  sourceMissing: boolean
}

export function usePausedRecordingDraft(
  captureId: string | null,
  state: RecordingPauseState,
  access: RecordingPausedSettingsAccess | undefined,
  control: (request?: RecordingResumeRequest) => Promise<boolean>,
  report: (message: string) => void,
) {
  const draft = useRef<PausedDraft | undefined>(undefined)
  useLayoutEffect(() => { draft.current = undefined }, [captureId])
  useLayoutEffect(() => {
    if (state === 'recording') draft.current = undefined
  }, [state])

  const stage = useCallback((patch: RecordingPausedSettingsPatch, sourceMissing?: boolean) => {
    if (!captureId || state !== 'paused' || !access) return
    const current = draft.current ?? { revision: access.revision, patch: {}, sourceMissing: false }
    const updated = { ...current.patch, ...patch }
    if (sourceMissing) delete updated.source
    draft.current = {
      revision: current.revision,
      patch: updated,
      sourceMissing: sourceMissing ?? current.sourceMissing,
    }
  }, [captureId, state, access])

  const run = useCallback((mode?: RecordingResumeMode) => {
    const current = draft.current
    if (state !== 'paused' || !access || !current) {
      void control(mode ? { mode } : undefined)
      return
    }
    if (current.sourceMissing && mode !== 'camera_only') {
      report('Choose a source before resuming the recording.')
      return
    }
    void control({
      mode,
      settings: current.patch,
      expectedRevision: current.revision,
      onSettingsStaged: (revision) => {
        if (draft.current === current) draft.current = { ...current, revision, patch: {} }
      },
    })
  }, [state, access, control, report])
  const adoptConfiguredSource = useCallback((revision: number) => {
    if (!captureId || state !== 'paused' || !Number.isSafeInteger(revision)) return
    const current = draft.current ?? { revision, patch: {}, sourceMissing: false }
    const patch = { ...current.patch }
    delete patch.source
    draft.current = { revision, patch, sourceMissing: false }
  }, [captureId, state])
  return { stage, run, adoptConfiguredSource }
}
