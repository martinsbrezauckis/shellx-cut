import type { ShellUpdateState } from './updateState'

/** Automatic checks are available to both desktop install modes. The bridge
 * may still be loading, so hide the controls only when it reports no updater. */
export function updateChecksView(state: ShellUpdateState | null, stored: boolean | null) {
  const available = state?.supported !== false
  return {
    available,
    switchChecked: stored ?? true,
    aboutAutomaticLine: available
      ? `Automatic update checks: ${stored === null ? 'unknown' : stored ? 'on' : 'off'}`
      : null,
  }
}
