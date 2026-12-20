import { callVerb } from '../lib/client'
import type { StudioEventPayload } from '../panels/Record/studioTypes'

export async function indicator(command: 'begin_recording_indicator' | 'end_recording_indicator', captureId: string): Promise<string | null> {
  const shell = (window as unknown as { __TAURI__?: { core?: { invoke?: (name: string, args: object) => Promise<unknown> } } }).__TAURI__
  if (!shell?.core?.invoke) return null
  try {
    const result = await shell.core.invoke(command, { captureId }) as { applied?: boolean; reason?: string | null }
    return result.applied === true ? null : result.reason ?? 'The desktop did not confirm its recording indicator.'
  } catch (error) {
    return `Desktop recording indicator failed: ${error instanceof Error ? error.message : 'unknown error'}`
  }
}

export async function appendInitialStudioEvent(captureId: string, event: StudioEventPayload): Promise<boolean> {
  try {
    const reply = await callVerb('screen_record.studio_event', { capture_id: captureId, event: { t_ms: 0, ...event } })
    const saved = (reply.result as { last_event?: { source?: string; kind?: string; t_ms?: number } } | undefined)?.last_event
    return reply.ok && saved?.source === event.source && saved?.kind === event.kind && saved?.t_ms === 0
  } catch { return false }
}
