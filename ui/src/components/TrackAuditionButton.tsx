import { useCallback, useEffect, useRef, useState } from 'react'
import { Icon } from '../icons'
import { IconButton } from '../ds/controls'
import { publishUserActionMessage } from '../lib/userActionFeedback'
import { callVerb, exportUrl } from '../lib/client'
import { editorMedia } from '../lib/editorMedia'
import type { MediaBinding } from '../lib/privateMediaHandle'
import { trackAuditionExportError } from './trackAuditionModel'

type AuditionState = 'idle' | 'busy' | 'playing' | 'error'
type AuditionSurface = 'timeline' | 'mixer'

interface ActiveAudition {
  token: symbol
  stop: () => void
}

let activeAudition: ActiveAudition | null = null

/** What a person reads when a track cannot be heard; the engine's own words stay out of it. */
const PLAYBACK_BLOCKED = 'Playback was blocked. Click Listen again to retry.'
const PLAYBACK_FAILED = 'This track could not be played. Try again.'
const PREPARE_FAILED = 'This track could not be prepared for listening. Try again.'

function playbackErrorMessage(error: unknown): string {
  return error instanceof DOMException && error.name === 'NotAllowedError' ? PLAYBACK_BLOCKED : PLAYBACK_FAILED
}

export function TrackAuditionButton({
  trackId,
  revisionKey,
  surface,
}: {
  trackId: string
  /** Project identity + latest edit id. A change makes any rendered stem stale. */
  revisionKey: string
  surface: AuditionSurface
}) {
  const [state, setState] = useState<AuditionState>('idle')
  const [error, setError] = useState<string | null>(null)
  const audioRef = useRef<HTMLAudioElement | null>(null)
  const tokenRef = useRef(Symbol(`track-audition:${surface}:${trackId}`))
  const requestRef = useRef(0)
  const mountedRef = useRef(true)
  const readyRef = useRef<{ revision: string } | null>(null)
  const mediaBindingRef = useRef<MediaBinding | null>(null)

  const clearActive = useCallback(() => {
    if (activeAudition?.token === tokenRef.current) activeAudition = null
  }, [])

  const stop = useCallback(() => {
    requestRef.current += 1
    const audio = audioRef.current
    if (audio) {
      audio.onended = null
      audio.onerror = null
      audio.pause()
    }
    clearActive()
    if (mountedRef.current) {
      setState('idle')
      setError(null)
    }
  }, [clearActive])

  const fail = useCallback((message: string, request: number, discardReady = false) => {
    if (!mountedRef.current || request !== requestRef.current) return
    if (discardReady) readyRef.current = null
    clearActive()
    setState('error')
    setError(message)
    // Never hover-only: the sentence is also a message. A blocked playback is a refusal (neutral, leaves by itself);
    // a failure stays until dismissed.
    publishUserActionMessage(message, { source: 'track-listen', code: message === PLAYBACK_BLOCKED ? 'not_now' : 'track_listen_failed' })
  }, [clearActive])

  const playReady = useCallback(async (request: number) => {
    const audio = audioRef.current
    if (!audio) return
    audio.currentTime = 0
    audio.onended = () => {
      if (!mountedRef.current || request !== requestRef.current) return
      clearActive()
      setState('idle')
      setError(null)
    }
    // The scoped media binding renews an expired handle before reporting a
    // persistent error. A direct onerror would mark a recoverable Range miss
    // as a failed listen while its replacement URL was still loading.
    audio.onerror = null
    try {
      await audio.play()
      if (!mountedRef.current || request !== requestRef.current) {
        audio.pause()
        return
      }
      setState('playing')
      setError(null)
    } catch (playbackError) {
      fail(playbackErrorMessage(playbackError), request)
    }
  }, [clearActive, fail])

  const toggle = useCallback(async () => {
    if (state === 'playing') {
      stop()
      return
    }
    if (state === 'busy') return

    activeAudition?.stop()
    const request = requestRef.current + 1
    requestRef.current = request
    activeAudition = { token: tokenRef.current, stop }
    setState('busy')
    setError(null)

    const cached = readyRef.current
    if (cached?.revision === revisionKey && audioRef.current?.src && mediaBindingRef.current) {
      try { await mediaBindingRef.current.refresh() } catch { return }
      await playReady(request)
      return
    }

    let mediaFailureReported = false
    try {
      const result = await callVerb('export.audio', {
        format: 'mp3',
        track: trackId,
        scratch: `listen_${trackId.toLowerCase().replace(/[^a-z0-9_]/g, '_').slice(0, 25)}`,
        rationale: `${surface} per-track listen`,
      })
      if (!mountedRef.current || request !== requestRef.current || activeAudition?.token !== tokenRef.current) return
      if (trackAuditionExportError(result)) {
        fail(PREPARE_FAILED, request, true)
        return
      }
      const path = (result.result as { path: string }).path
      const baseUrl = exportUrl(path)
      const url = `${baseUrl}${baseUrl.includes('?') ? '&' : '?'}v=${encodeURIComponent(revisionKey || '0')}`
      const audio = audioRef.current
      if (!audio) return
      mediaBindingRef.current?.dispose()
      mediaBindingRef.current = null
      let prepared = false
      const binding = await editorMedia.bindMedia(audio, url, () => {
        mediaFailureReported = true
        fail(prepared ? PLAYBACK_FAILED : PREPARE_FAILED, request, true)
      })
      if (!mountedRef.current || request !== requestRef.current) {
        binding.dispose()
        return
      }
      mediaBindingRef.current = binding
      prepared = true
      readyRef.current = { revision: revisionKey }
      await playReady(request)
    } catch (exportError) {
      void exportError
      if (!mediaFailureReported) fail(PREPARE_FAILED, request, true)
    }
  }, [fail, playReady, revisionKey, state, stop, surface, trackId])

  useEffect(() => {
    requestRef.current += 1
    mediaBindingRef.current?.dispose()
    mediaBindingRef.current = null
    const audio = audioRef.current
    if (audio) {
      audio.onended = null
      audio.onerror = null
      audio.pause()
      audio.removeAttribute('src')
      audio.load()
    }
    readyRef.current = null
    clearActive()
    setState('idle')
    setError(null)
  }, [clearActive, revisionKey, trackId])

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
      requestRef.current += 1
      mediaBindingRef.current?.dispose()
      mediaBindingRef.current = null
      const audio = audioRef.current
      if (audio) {
        audio.onended = null
        audio.onerror = null
        audio.pause()
        audio.removeAttribute('src')
        audio.load()
      }
      clearActive()
    }
  }, [clearActive])

  const title = state === 'playing'
    ? `Stop listening to ${trackId}`
    : state === 'busy'
      ? 'Preparing this track.'
      : error || `Listen to ${trackId} only`
  // The accessible name says what the button does now; the tooltip is the same short sentence.
  return (
    <>
      <IconButton
        size={surface === 'timeline' ? 'track' : 'xs'}
        variant="quiet"
        className={`track-audition track-audition--${surface}`}
        data-cut-action="track-listen"
        data-cut-listen-track={surface === 'timeline' ? trackId : undefined}
        data-cut-mixer-listen={surface === 'mixer' ? trackId : undefined}
        data-cut-audition-state={state}
        data-cut-audition-error={error || undefined}
        label={title}
        tooltip={title}
        pressed={state === 'playing'}
        busy={state === 'busy' ? true : undefined}
        onMouseDown={surface === 'timeline' ? (event) => event.stopPropagation() : undefined}
        onClick={() => void toggle()}
        icon={<Icon name={state === 'error' ? 'warning' : state === 'playing' ? 'stop' : 'play'} size={14} />}
      />
      <audio ref={audioRef} hidden preload="none" />
    </>
  )
}
