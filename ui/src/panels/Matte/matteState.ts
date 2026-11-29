// panels/Matte/matteState — which ONE state the Remove background drawer shows at its top.
// Pure: no React. The drawer builds the conditions of its state group (`matte-state`) itself, with the
// rule ids written where the group is drawn (the greying check reads them there).

export type MatteProbeState = 'probing' | 'error' | 'absent' | 'ready'

/** The tool is usable when either tier is installed (Premium is a complete path, not an add-on to the base card). */
export function matteToolReady(probeState: MatteProbeState, premiumReady: boolean): boolean {
  return probeState === 'ready' || (probeState === 'absent' && premiumReady)
}
