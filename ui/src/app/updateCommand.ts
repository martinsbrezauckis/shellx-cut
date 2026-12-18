import { UI_RELAY_ARGUMENT_KEYS } from '../lib/events'
import { checkForAgentUpdates, getLaunchUpdatePreference, getShellUpdateState, type LaunchUpdatePreference } from '../lib/tauri'
import { describeUpdateStatus, isLinkOnly, safeUpdateError, shouldShowUpdateButton, type ShellUpdateState } from '../lib/updateState'

/** Only suggest an action the person can take in About for this snapshot. */
export function installInstruction(state: ShellUpdateState): string {
  if (!state.supported || state.status === 'unsupported') return 'Ask the person to get newer versions from the ShellX Cut release page.'
  if (state.installing || state.checking) return 'Wait for the current update operation to finish, then read the status again.'
  if (!shouldShowUpdateButton(state)) return 'No update is currently offered in About.'
  return isLinkOnly(state)
    ? 'Ask the person to open the release page from About and install the new deb or rpm package with their package manager.'
    : 'Ask the person to press Install & restart in About.'
}

type UpdateApi = {
  read: () => Promise<ShellUpdateState | null>
  preference: () => Promise<LaunchUpdatePreference | null>
  check: () => Promise<ShellUpdateState | null>
}
const shell: UpdateApi = { read: getShellUpdateState, preference: getLaunchUpdatePreference, check: checkForAgentUpdates }
const unavailable = () => ({ ok: false as const, message: 'Update settings are unavailable outside the desktop app or the desktop app did not answer.', suggested_action: 'Open ShellX Cut on the desktop and try again.' })
const invalid = (operation?: unknown) => ({ ok: false as const, message: 'That update operation is not available.', cause: 'An assistant can only read update status or ask the app to check for updates.', suggested_action: operation === 'set_check_on_launch' ? 'Ask the person to change Settings > Storage & privacy > Check for app updates automatically. Use read or check for update status.' : 'Ask the person to press Install & restart in Settings > About. Use read or check for update status.' })
let checkInFlight = false
export async function handleUpdateCommand(args: Record<string, unknown>, api: UpdateApi = shell) {
  const operation = args.operation
  if (typeof operation !== 'string' || !['read', 'check'].includes(operation)) return invalid(operation)
  const snapshot = await api.read()
  const preference = await api.preference()
  if (!snapshot || !preference) return unavailable()
  if (Object.keys(args).some((key) => !['operation', ...UI_RELAY_ARGUMENT_KEYS].includes(key))) return invalid()
  if (operation === 'check' && snapshot.installing) return { ok: false as const, message: describeUpdateStatus(snapshot).text, suggested_action: 'Wait for the update to finish, then check again.' }
  if (operation === 'check' && !snapshot.supported) return { ok: false as const, message: describeUpdateStatus(snapshot).text, suggested_action: 'Open the ShellX Cut release page to get a newer version.' }
  let state = snapshot
  let changed = false
  const joinedCheck = operation === 'check' && checkInFlight
  if (joinedCheck && !state.checking) {
    // The shell broadcasts its busy snapshot just after the request starts.
    // Wait for that real snapshot instead of reporting a stale idle one.
    for (let attempt = 0; attempt < 25 && checkInFlight && !state.checking; attempt++) {
      await new Promise((resolve) => setTimeout(resolve, 20))
      const latest = await api.read()
      if (!latest) return unavailable()
      state = latest
    }
    if (checkInFlight && !state.checking) return { ok: false as const, message: 'The update check has started, but its status is not available yet.', suggested_action: 'Wait a moment and read the update status again.' }
  }
  if (operation === 'check' && !state.checking && !joinedCheck) {
    checkInFlight = true
    try {
      const result = await api.check()
      if (!result) return unavailable()
      state = result
      changed = result.agent_check_performed ?? !result.checking
    } finally { checkInFlight = false }
  }
  let sentence = describeUpdateStatus(state).text
  // About keeps the offer visible after a failed attempt and explains what went wrong.
  if (state.status === 'available' && state.error && !state.checking && !state.installing) {
    sentence += ` Last attempt failed: ${safeUpdateError(state.error)}`
  }
  return { ok: true as const, changed, data: { current: state.current, checked: state.checked_at != null, checked_at: state.checked_at ?? null, next_check_after: state.next_check_after ?? null, checking: state.checking, offered_version: state.status === 'available' ? state.version ?? null : null, check_on_launch: preference.check_on_launch, sentence, install: installInstruction(state) } }
}
