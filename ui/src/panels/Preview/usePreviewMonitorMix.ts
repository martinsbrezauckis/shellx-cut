import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { callVerb, exportUrl } from '../../lib/client'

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
  const usableMixUrl = !changedInEdit && mixForScope === mixScope ? mixUrl : null

  // An old request can complete after this edit or project changes. Its epoch
  // prevents attaching its URL or failure to a different edit.
  useLayoutEffect(() => {
    currentMixScope.current = mixScope
    mixEpoch.current += 1
    const audio = audioRef.current
    if (audio) {
      try { audio.pause(); audio.removeAttribute('src'); audio.load() } catch { /* element gone */ }
    }
    setMixUrl(null)
    setMixForScope(null)
    setMixProblem(null)
  }, [audioRef, mixScope])

  const ensureMix = useCallback(async () => {
    if (!audioOn || changedInEdit || mixBusy || mixForScope === mixScope) return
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
  }, [audioOn, changedInEdit, mixBusy, mixForScope, mixScope, headOpId])

  useEffect(() => {
    if (audioOn && rate === 1) void ensureMix()
  }, [audioOn, rate, ensureMix])
  useEffect(() => {
    if (!audioOn || changedInEdit || mixForScope === mixScope) return
    const timer = setTimeout(() => { void ensureMix() }, 700)
    return () => clearTimeout(timer)
  }, [audioOn, changedInEdit, mixScope, mixForScope, ensureMix])

  return {
    usableMixUrl,
    mixBusy,
    mixPending: !changedInEdit && mixForScope !== mixScope,
    mixProblem: mixForScope === mixScope ? mixProblem : null,
  }
}
