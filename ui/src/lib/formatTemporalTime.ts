/** Compact M:SS.mmm labels for source and project times. Minutes can exceed 59. */
export function formatTemporalTime(atMs: number): string {
  const total = Math.max(0, Math.round(atMs))
  const minutes = Math.floor(total / 60_000)
  const seconds = Math.floor((total % 60_000) / 1_000)
  const milliseconds = total % 1_000
  return `${minutes}:${String(seconds).padStart(2, '0')}.${String(milliseconds).padStart(3, '0')}`
}
