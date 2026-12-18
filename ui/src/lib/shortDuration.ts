/** Compact duration for media cards and timeline labels, e.g. 4.2s or 1:03. */
export function shortDuration(ms: number): string {
  // At 59.95 seconds the tenths display would already read 60.0s.
  if (ms < 59_950) return `${(ms / 1000).toFixed(1)}s`
  const seconds = Math.round(ms / 1000)
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`
}
