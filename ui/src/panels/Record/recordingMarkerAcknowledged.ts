/** A marker is only announced after the Studio journal echoes the accepted event. */
export function recordingMarkerAcknowledged(value: unknown, expectedLabel: string): boolean {
  if (!value || typeof value !== 'object') return false
  const result = value as { last_event?: unknown }
  if (!result.last_event || typeof result.last_event !== 'object') return false
  const event = result.last_event as Record<string, unknown>
  return event.source === 'recording'
    && event.kind === 'marker'
    && event.label === expectedLabel
    && typeof event.logical_ts === 'number'
    && Number.isSafeInteger(event.logical_ts)
    && event.logical_ts >= 0
}
