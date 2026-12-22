import { pickExportOutput, pickFolder } from '../lib/tauri'
import { refreshOutputFolder } from '../lib/exportDestination'
import { EXPORT_OPTIONS } from './model'
import type { OutputFolderStatus } from '../lib/outputFolderStatus'

export function linuxSaveAsDirectory(status: OutputFolderStatus | null): string | null {
  if (!status?.usable || !status.resolved_dir?.startsWith('/')) return null
  const dir = status.resolved_dir.replace(/\/+$/, '') || '/'
  // A project opened from temporary storage must not make a disposable export the default.
  if (status.destination === 'project_exports' && /^\/(?:tmp|var\/tmp|run\/user)(?:\/|$)/.test(dir)) return null
  return dir
}

export async function exportSaveAs(
  opt: (typeof EXPORT_OPTIONS)[number],
  openingProject: { key: string; origin?: string },
  currentProjectKey: () => string | null,
  run: (path: string, key: string, origin?: string) => Promise<void>,
  note: (message: string) => void,
  choose: typeof pickExportOutput = pickExportOutput,
  defaultDirectory?: string | null,
): Promise<void> {
  const path = await choose({
    title: `Save ${opt.label} — ShellX Cut`,
    defaultPath: defaultDirectory ? `${defaultDirectory.replace(/\/+$/, '')}/${opt.defaultPath}` : opt.defaultPath,
    filters: opt.filters,
  })
  if (!path) return
  if (openingProject.key !== currentProjectKey()) {
    note('The project changed. Choose Export again.')
    return
  }
  await run(path, openingProject.key, openingProject.origin)
}

export async function exportSaveAsWithCurrentFolder(
  opt: (typeof EXPORT_OPTIONS)[number],
  openingProject: { key: string; origin?: string },
  currentProjectKey: () => string | null,
  run: (path: string, key: string, origin?: string) => Promise<void>,
  note: (message: string) => void,
  linux: boolean,
  readFolder: typeof refreshOutputFolder = refreshOutputFolder,
  chooseFolder: typeof pickFolder = pickFolder,
  choose: typeof pickExportOutput = pickExportOutput,
): Promise<void> {
  let directory = linux ? linuxSaveAsDirectory(await readFolder()) : null
  if (linux && !directory) {
    note('Choose a folder for this export. The current default is unavailable or temporary.')
    directory = await chooseFolder({ title: 'Choose a folder for this export — ShellX Cut' })
    if (!directory) return
    if (!directory.startsWith('/')) { note('Choose a full folder path and try again.'); return }
  }
  await exportSaveAs(opt, openingProject, currentProjectKey, run, note, choose, directory)
}
