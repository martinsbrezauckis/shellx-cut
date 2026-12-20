import { pickExportOutput } from '../lib/tauri'
import { EXPORT_OPTIONS } from './model'

export async function exportSaveAs(
  opt: (typeof EXPORT_OPTIONS)[number],
  openingProject: { key: string; origin?: string },
  currentProjectKey: () => string | null,
  run: (path: string, key: string, origin?: string) => Promise<void>,
  note: (message: string) => void,
  choose: typeof pickExportOutput = pickExportOutput,
): Promise<void> {
  const path = await choose({
    title: `Save ${opt.label} — ShellX Cut`,
    defaultPath: opt.defaultPath,
    filters: opt.filters,
  })
  if (!path) return
  if (openingProject.key !== currentProjectKey()) {
    note('The project changed. Choose Export again.')
    return
  }
  await run(path, openingProject.key, openingProject.origin)
}
