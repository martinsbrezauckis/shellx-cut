// The conditions of the Settings greying rules, as pure functions. Each maps a
// rule id (grey/settings.ts, grey/common.ts) to true ONLY when the condition
// definitely holds; an unknown fact is never a grey (GREYING.md P6). The
// components compute the facts once and feed every control from these.

import type { GreyConditions } from '../../lib/availability/types'

/** The Health & recovery check as the cache area sees it. */
export type HealthCheckState = 'running' | 'incomplete' | 'ready'

export function healthCheckState(input: { refreshing: boolean; hasCompleteMediaCheck: boolean }): HealthCheckState {
  if (input.refreshing) return 'running'
  return input.hasCompleteMediaCheck ? 'ready' : 'incomplete'
}

/** Check rebuild size / Rebuild missing files. First true entry decides. */
export function cacheRebuildConditions(input: {
  taskRunning: boolean
  health: HealthCheckState
  /** The finished check found nothing to rebuild. */
  nothingMissing: boolean
}): GreyConditions {
  return {
    'settings.cache-task-running': input.taskRunning,
    'settings.health-check-running': input.health === 'running',
    'settings.health-check-needed': input.health === 'incomplete',
    'settings.cache-nothing-missing': input.health === 'ready' && input.nothingMissing,
  }
}

/** Find old files / Delete these files / Keep files: only a running cache task blocks them. */
export function cacheCleanupConditions(input: { taskRunning: boolean }): GreyConditions {
  return { 'settings.cache-task-running': input.taskRunning }
}

/** Use default (caption model). `known` is false until the card says which model is active. */
export function sttDefaultConditions(input: { known: boolean; isDefault: boolean }): GreyConditions {
  return { 'settings.stt-already-default': input.known && input.isDefault }
}

/** Clear (default export folder). `loaded` is false until the folder status was read. */
export function exportClearConditions(input: { loaded: boolean; hasFolder: boolean }): GreyConditions {
  return { 'settings.export-folder-default': input.loaded && !input.hasFolder }
}

/** The Agent control rows: the connection details are being read. */
export function agentDetailsConditions(input: { loading: boolean }): GreyConditions {
  return { 'settings.agent-details-loading': input.loading }
}

/** A card page while the machine report has not arrived (and no check failed). */
export function machineCheckConditions(input: { loading: boolean }): GreyConditions {
  return { 'settings.machine-check-running': input.loading }
}
