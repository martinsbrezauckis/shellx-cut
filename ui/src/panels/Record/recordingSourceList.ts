// The entries of the Record page's source list (the shared Select): pure, so a Node test can read them.
// Values are the ones the old native list used: "mon:<index>" for a display, "win:<id>" for a window and
// "" for "no window chosen yet". A long window title is cut for the list and the button; the whole title is the
// entry's accessible name and its tooltip, so nothing is lost and a long title never widens the page.
import type { SelectEntry } from '../../ds/inputs'

export interface SourceMonitor { index: number; name: string; width: number; height: number; primary: boolean }
export interface SourceWindow { id: string; title: string; app: string }

/** Longest label drawn for one window entry (characters, ellipsis included). */
export const WINDOW_LABEL_LIMIT = 72

export function monitorLabel(monitor: SourceMonitor, monitorCount: number): string {
  return `${monitorCount >= 2 ? `Monitor ${monitor.index}` : 'Full screen'}${monitor.name ? ` — ${monitor.name}` : ''}${monitor.width && monitor.height ? ` (${monitor.width}×${monitor.height})` : ''}${monitor.primary && monitorCount >= 2 ? ' (primary)' : ''}`
}

export function windowFullLabel(window: SourceWindow): string {
  return `${window.title}${window.app ? ` — ${window.app}` : ''}`
}

/** The label drawn for a window: the title is cut first, the application name stays whole. */
export function windowShortLabel(window: SourceWindow, limit = WINDOW_LABEL_LIMIT): string {
  const full = windowFullLabel(window)
  if (full.length <= limit) return full
  const tail = window.app ? ` — ${window.app}` : ''
  const room = Math.max(8, limit - tail.length - 1)
  const title = window.title.length > room ? `${window.title.slice(0, room).trimEnd()}…` : window.title
  const cut = `${title}${tail}`
  return cut.length <= limit + 1 ? cut : `${cut.slice(0, limit).trimEnd()}…`
}

export function displayEntries(monitors: readonly SourceMonitor[]): SelectEntry[] {
  const list = monitors.length >= 1 ? monitors : [{ index: 1, name: '', width: 0, height: 0, primary: true }]
  return [{
    group: monitors.length >= 2 ? 'Displays' : 'Screen',
    options: list.map((monitor) => ({ value: `mon:${monitor.index}`, label: monitorLabel(monitor, monitors.length) })),
  }]
}

export function windowEntries(windows: readonly SourceWindow[]): SelectEntry[] {
  return [{
    group: 'App windows — record one window',
    options: [
      { value: '', label: 'Choose an application…' },
      ...windows.map((window) => {
        const full = windowFullLabel(window)
        const label = windowShortLabel(window)
        return label === full
          ? { value: `win:${window.id}`, label }
          : { value: `win:${window.id}`, label, title: full, props: { 'aria-label': full } }
      }),
    ],
  }]
}
