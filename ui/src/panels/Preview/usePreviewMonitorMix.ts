import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { callVerb, exportUrl } from '../../lib/client'
import { events } from '../../lib/events'
import { releaseMediaElement } from './mediaElementRelease'
import { fetchProjectSync } from '../../lib/projectSync'

/** Scratch audio for the current edit, invalidated before the next paint. */
export function usePreviewMonitorMix(
  audioRef: RefObject<HTMLAudioElement | null>,
  projectKey: string | null,
  headOpId: string | undefined,
  audioOn: boolean,
  rate: number,
  changedInEdit: boolean,
) {
  const [mixUrl, setMixUrl] = useState<string | null>(null)
  const [mixForScope, setMixForScope] = useState<string | null>(null)
  const [mixProblem, setMixProblem] = useState<string | null>(null)
  const [mixBusy, setMixBusy] = useState(false)
  const mixScope = JSON.stringify([projectKey, headOpId ?? '0', changedInEdit])
  const mixEpoch = useRef(0)
  const currentMixScope = useRef(mixScope)
  const mixBuf = useRef<'a' | 'b'>('a')
  const mixPending = projectKey !== null && !changedInEdit && mixForScope !== mixScope
  const usableMixUrl = !changedInEdit && mixForScope === mixScope ? mixUrl : null

  // An old request can complete after this edit or project changes. Its epoch
  // prevents attaching its URL or failure to a different edit.
  useLayoutEffect(() => {
    currentMixScope.current = mixScope
    mixEpoch.current += 1
    releaseMediaElement(audioRef.current)
    setMixUrl(null)
    setMixForScope(null)
    setMixProblem(null)

    // The engine event precedes the replacement snapshot. Stop even an
    // already attached preload without waiting for React to remount Preview.
    const unsubscribe = events.onEvent(event => {
      if (event.type !== 'project_changed') return
      mixEpoch.current += 1
      currentMixScope.current = ''
      releaseMediaElement(audioRef.current)
      setMixUrl(null)
      setMixProblem(null)
    })
    return () => {
      mixEpoch.current += 1
      unsubscribe()
    }
  }, [audioRef, mixScope])

  const ensureMix = useCallback(async () => {
    if (!audioOn || !mixPending || mixBusy || mixScope !== currentMixScope.current) return
    const requestEpoch = mixEpoch.current
    setMixBusy(true)
    try {
      // Alternating scratch files avoid overwriting the one being played.
      const buf = mixBuf.current === 'a' ? 'b' : 'a'
      const response = await callVerb('export.audio', {
        format: 'mp3', scratch: `monitor_${buf}`, rationale: 'timeline audio monitor',
      })
      if (requestEpoch !== mixEpoch.current || mixScope !== currentMixScope.current) return
      const result = response.ok ? response.result as { path?: string; audio_mix?: { state: string; message: string } } : undefined
      if (result?.path) {
        // A project switch can detach the old store before its event reaches
        // Preview. Check the engine before binding a reusable scratch slot.
        // Pulling from the head normally returns just an empty delta.
        // Older projects without an origin digest retain the local epoch check.
        if (projectKey.startsWith('sha256:')) {
          const sync = await fetchProjectSync(headOpId)
          if (requestEpoch !== mixEpoch.current || mixScope !== currentMixScope.current) return
          if (!sync) throw new Error('Could not verify the monitor mix')
          if (sync.mode === 'no_project') return
          const identity = sync.mode === 'delta' ? sync.delta.project_identity : sync.project.project_identity
          const revision = sync.mode === 'delta' ? sync.delta.project_revision : sync.projectRevision
          if (identity?.origin_path_sha256 !== projectKey || revision !== headOpId) return
        }
        mixBuf.current = buf
        const base = exportUrl(result.path)
        setMixUrl(`${base}${base.includes('?') ? '&' : '?'}v=${encodeURIComponent(headOpId ?? '0')}`)
        setMixProblem(result.audio_mix?.state === 'muted' ? result.audio_mix.message : null)
      } else {
        setMixUrl(null)
        const reason = response.ok ? 'Cut did not return a sound mix.' : response.error?.message?.trim() || 'Timeline sound could not be updated.'
        const action = response.ok ? 'Check the audio tracks, then make an edit to retry.'
          : response.error?.suggested_action?.trim() || 'Check the audio tracks, then make an edit to retry.'
        setMixProblem(`${reason} ${action}`)
      }
    } catch {
      if (requestEpoch === mixEpoch.current && mixScope === currentMixScope.current) {
        setMixUrl(null)
        setMixProblem('Timeline sound could not be updated. Check the connection, then make an edit to retry.')
      }
    } finally {
      // Resolve this edit even without audio; the pre-warm must not retry every
      // 700 ms and make the Audio control pulse continuously.
      if (requestEpoch === mixEpoch.current && mixScope === currentMixScope.current) setMixForScope(mixScope)
      setMixBusy(false)
    }
  }, [audioOn, mixPending, mixBusy, mixScope, headOpId, projectKey])

  useEffect(() => {
    if (audioOn && rate === 1) void ensureMix()
  }, [audioOn, rate, ensureMix])
  useEffect(() => {
    if (!audioOn || !mixPending) return
    const timer = setTimeout(() => { void ensureMix() }, 700)
    return () => clearTimeout(timer)
  }, [audioOn, mixPending, ensureMix])

  return {
    usableMixUrl,
    mixBusy,
    mixPending,
    mixProblem: mixForScope === mixScope ? mixProblem : null,
  }
}
