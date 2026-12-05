// A media link authorizes one read-only resource. The long-lived editor
// credential goes only in the mint request, never in an image/video URL.

export type MediaTicket = { url: string; expiresAt: number }
export type MediaBinding = { refresh: () => Promise<void>; dispose: () => void }
export type MediaFailure = (error: Error) => void

const recovery = new WeakMap<HTMLMediaElement, { dispose: () => void; expiresAt: number; renewing: boolean }>()
const MEDIA_ERR_ABORTED = 1
/** A network miss from an expired link is being renewed, not a codec verdict. */
export function mediaHandleIsRecovering(element: HTMLMediaElement): boolean {
  const state = recovery.get(element)
  return !!state && (state.renewing || Date.now() >= state.expiresAt)
}

type SessionReader = () => Promise<string | null>
type MediaFetcher = (input: string, init?: RequestInit) => Promise<Response>

export function createPrivateMediaClient(readSession: SessionReader, fetcher: MediaFetcher = fetch) {
  async function mint(resource: string): Promise<MediaTicket> {
    if (!resource.startsWith('/') || resource.startsWith('//') || resource.includes('#')) {
      throw new Error('Cut could not open this media resource.')
    }
    const session = await readSession()
    // The browser editor retains its current route until external admission
    // supplies its explicit token flow. Only the owned window has this grant.
    if (!session) return { url: resource, expiresAt: Infinity }
    const response = await fetcher('/api/media-handle', {
      method: 'POST',
      headers: { 'content-type': 'application/json', Authorization: `Bearer ${session}` },
      body: JSON.stringify({ resource }),
      cache: 'no-store',
      redirect: 'error',
    })
    const result = await response.json().catch(() => null) as { ok?: boolean; url?: string; expires_in_ms?: number; error?: { message?: string } } | null
    if (!response.ok || !result?.ok || !result.url || !/^\/api\/media\/[a-f0-9]{64}$/.test(result.url)) {
      throw new Error(result?.error?.message || 'Cut could not open this media resource.')
    }
    const lifetime = result.expires_in_ms
    if (typeof lifetime !== 'number' || !Number.isFinite(lifetime) || lifetime <= 0 || lifetime > 60_000) {
      throw new Error('Cut returned an invalid media link lifetime.')
    }
    return { url: result.url, expiresAt: Date.now() + lifetime - 1000 }
  }

  async function bindMedia(element: HTMLMediaElement, resource: string, onFailure: MediaFailure, signal?: AbortSignal): Promise<MediaBinding> {
    let disposed = false
    let cancelLoad: (() => void) | undefined
    let ticket: MediaTicket | null = null
    let renewing = false
    let retries = 0
    const sourceWasReplaced = () => !!ticket && element.getAttribute('src') !== ticket.url
    const currentErrorCode = () => {
      if (element.currentSrc && element.currentSrc !== element.src) return undefined
      return element.error?.code
    }
    const state = { dispose, expiresAt: Infinity, renewing: false }

    function dispose() {
      disposed = true
      cancelLoad?.()
      element.removeEventListener('seeking', onSeek)
      element.removeEventListener('error', onError)
      element.removeEventListener('canplay', onReady)
      signal?.removeEventListener('abort', dispose)
      if (recovery.get(element) === state) recovery.delete(element)
    }

    const refresh = async () => {
      if (disposed || renewing || sourceWasReplaced()) return
      renewing = true
      const expiredTicket = !!ticket && Date.now() >= ticket.expiresAt
      state.renewing = expiredTicket
      const position = Number.isFinite(element.currentTime) ? element.currentTime : 0
      const resume = !element.paused
      try {
        const next = await mint(resource)
        if (disposed || sourceWasReplaced()) return
        ticket = next
        state.expiresAt = next.expiresAt
        const loaded = new Promise<boolean>((resolve, reject) => {
          const cancelled = () => {
            if (!sourceWasReplaced()) return false
            dispose()
            return true
          }
          const fail = (message: string) => { cleanup(); reject(new Error(message)) }
          const timeout = setTimeout(() => {
            if (!cancelled()) fail('Cut media did not load.')
          }, 10_000)
          const done = () => {
            if (cancelled()) return
            cleanup()
            resolve(true)
          }
          const failed = () => {
            if (cancelled()) return
            // A queued event can belong to the previous selection or arrive after its error was cleared.
            const code = currentErrorCode()
            if (!code) return
            if (code === MEDIA_ERR_ABORTED) cancelLoad?.()
            else fail('Cut media could not be decoded.')
          }
          const cleanup = () => {
            clearTimeout(timeout)
            cancelLoad = undefined
            element.removeEventListener('loadedmetadata', done)
            element.removeEventListener('error', failed)
            element.removeEventListener('abort', cancelled)
          }
          cancelLoad = () => { cleanup(); resolve(false) }
          element.addEventListener('loadedmetadata', done)
          element.addEventListener('error', failed)
          element.addEventListener('abort', cancelled)
        })
        element.src = next.url
        element.load()
        if (!await loaded || disposed || sourceWasReplaced()) return
        state.renewing = false
        if (position > 0) element.currentTime = Math.min(position, Number.isFinite(element.duration) ? element.duration : position)
        if (resume) await element.play()
      } catch (error) {
        cancelLoad?.()
        if (!disposed && !sourceWasReplaced() && !(error instanceof DOMException && error.name === 'AbortError')) {
          const failure = error instanceof Error ? error : new Error('Cut media could not be loaded.')
          onFailure(failure)
          throw failure
        }
      } finally {
        renewing = false
        state.renewing = false
      }
    }
    const onSeek = () => {
      if (disposed) return
      if (ticket && Date.now() >= ticket.expiresAt) void refresh().catch(() => {})
    }
    const onError = () => {
      if (disposed || renewing || sourceWasReplaced()) return
      const code = currentErrorCode()
      if (!code || code === MEDIA_ERR_ABORTED) return
      if (retries++ < 2) {
        void refresh().catch(() => {})
      }
      else onFailure(new Error('Cut media could not be played.'))
    }
    const onReady = () => { if (!disposed) retries = 0 }
    if (signal?.aborted) {
      dispose()
      return { refresh, dispose }
    }
    recovery.get(element)?.dispose()
    recovery.set(element, state)
    signal?.addEventListener('abort', dispose, { once: true })
    element.addEventListener('seeking', onSeek)
    element.addEventListener('error', onError)
    element.addEventListener('canplay', onReady)
    try { await refresh() } catch (error) {
      dispose()
      throw error
    }
    return { refresh, dispose }
  }

  async function bindImage(element: HTMLImageElement, resource: string, onFailure: MediaFailure): Promise<MediaBinding> {
    let disposed = false
    const refresh = async () => {
      if (disposed) return
      try {
        const ticket = await mint(resource)
        if (!disposed) element.src = ticket.url
      } catch (error) {
        if (!disposed) onFailure(error instanceof Error ? error : new Error('Cut picture could not be loaded.'))
      }
    }
    const onError = () => onFailure(new Error('Cut picture could not be displayed.'))
    element.addEventListener('error', onError)
    await refresh()
    return { refresh, dispose: () => { disposed = true; element.removeEventListener('error', onError) } }
  }

  async function download(resource: string, filename: string): Promise<MediaTicket> {
    const ticket = await mint(resource)
    const link = document.createElement('a')
    link.href = ticket.url
    link.download = filename
    document.body.append(link)
    link.click()
    link.remove()
    return ticket
  }

  return { mint, bindMedia, bindImage, download }
}
