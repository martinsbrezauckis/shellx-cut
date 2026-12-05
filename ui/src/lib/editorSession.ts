// The owned desktop window's private engine credential stays in page memory.
// Browser and adopted-engine pages retain their existing B0 transport until
// the external connection admission is installed.

import { nativeEditorSession } from './tauri'

let cached: Promise<string | null> | null = null
let lastFailure: string | null = null

/** Keep a refused private connection visible without flooding reconnect notices. */
export function reportEditorConnectionFailure(message: string): void {
  if (typeof document === 'undefined' || !message.trim() || message === lastFailure) return
  lastFailure = message
  document.dispatchEvent(new CustomEvent('cut:user-action-feedback', {
    detail: { message, source: 'app', code: 'private_connection_refused', persistent: true },
  }))
}

export function privateEditorSession(): Promise<string | null> {
  if (!cached) cached = nativeEditorSession().then(session => {
    lastFailure = null
    return session
  }).catch(error => {
    cached = null
    reportEditorConnectionFailure(error instanceof Error ? error.message : 'The desktop editor connection is unavailable. Restart Cut and try again.')
    throw error
  })
  return cached
}

export async function editorFetch(input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> {
  const session = await privateEditorSession()
  if (!session) return fetch(input, init)
  if (typeof location === 'undefined') throw new Error('Cut cannot reach its private editor connection.')
  const request = typeof Request !== 'undefined' && input instanceof Request ? input : null
  const target = new URL(request ? request.url : String(input), location.href)
  if (target.origin !== location.origin || target.username || target.password) {
    throw new Error('Cut cannot send its private session to another address.')
  }
  const headers = new Headers(init.headers ?? request?.headers)
  headers.set('Authorization', `Bearer ${session}`)
  return fetch(input, { ...init, headers, redirect: 'error' })
}
