// lib/updateChecks.ts — which update sentences and which automatic-check switch state a system gets.
//
// The truth lives in the desktop shell (app/desktop/src-tauri/src/update_state.rs, update_install_mode.rs,
// update_settings.rs):
//   Every desktop build (Windows, macOS, Linux AppImage, and Linux DEB/RPM): a launch check and a re-check every
//   6 hours, both governed by one stored preference (`check_on_launch`).
//   A Linux AppImage that can replace itself (writable, non-symlinked image with its runtime identity; see
//   update_install_mode.rs) checks and installs in the app (`mode: 'in_app'`), like Windows and macOS; Linux DEB/RPM
//   and any other AppImage check the same feed and show a notice/link to the release page (`mode: 'link_only'`,
//   never downloads or installs).
// The interface reads `supported` (false only when a snapshot reports no updater at all) and retains the
// `package-manager` branch below for `supported: false` snapshots; no snapshot (a browser build, or before the shell
// answers) keeps the general wording.
//
// Callers: panels/Environment/About, panels/Environment/UpdateNetworkSettings.

import type { ShellUpdateState } from './updateState'

export type UpdateChecksMode = 'automatic' | 'package-manager' | 'unknown'

/** The grey rule of the switch on a system whose updates come as packages (ui/src/lib/availability/grey/settings.ts). */
export const UPDATES_BY_PACKAGE_RULE = 'settings.updates-by-package-manager'

/** About, first sentence on Linux. It also states the shell's fact in the words the installed-app checks look for. */
export const LINUX_ABOUT_UPDATE_NOTE =
  'Linux builds update through deb/rpm packages instead and make no update request. To get a newer version, install a newer deb or rpm package yourself or with your package manager.'

/** Storage & privacy, Network activity, on Linux. */
export const LINUX_NETWORK_NOTE =
  'On Linux, ShellX Cut does not check for updates and sends no update request to GitHub. New versions come as deb or rpm packages that you install yourself or with your package manager.'

export interface UpdateChecksView {
  mode: UpdateChecksMode
  /** Linux only: replaces the paragraph that says the app contacts GitHub. null keeps the automatic-check disclosure. */
  networkNote: string | null
  /** What the switch shows: the stored preference where checks run, off where none can run. */
  switchChecked: boolean
  /** The grey rule that greys the switch in its place; null leaves it live. */
  switchGreyRule: typeof UPDATES_BY_PACKAGE_RULE | null
  /** Linux only: replaces About's paragraph about automatic checks. null keeps the general paragraph. */
  aboutNote: string | null
  /** About's "Automatic update checks: on" line; null where no automatic check exists to report. */
  aboutAutomaticLine: string | null
}

export function updateChecksMode(state: ShellUpdateState | null): UpdateChecksMode {
  if (!state) return 'unknown'
  return state.supported ? 'automatic' : 'package-manager'
}

/** `stored`: the preference the shell reports (null while unread). It only matters where checks exist. */
export function updateChecksView(state: ShellUpdateState | null, stored: boolean | null): UpdateChecksView {
  const mode = updateChecksMode(state)
  if (mode === 'package-manager') {
    return { mode, networkNote: LINUX_NETWORK_NOTE, switchChecked: false, switchGreyRule: UPDATES_BY_PACKAGE_RULE, aboutNote: LINUX_ABOUT_UPDATE_NOTE, aboutAutomaticLine: null }
  }
  return {
    mode,
    networkNote: null,
    switchChecked: stored ?? true,
    switchGreyRule: null,
    aboutNote: null,
    aboutAutomaticLine: `Automatic update checks: ${stored === null ? 'unknown' : stored ? 'on' : 'off'}`,
  }
}
