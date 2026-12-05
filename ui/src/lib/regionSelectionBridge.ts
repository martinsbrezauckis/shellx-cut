import { isTauri } from './tauri'
import type { RecordingRegionRect } from '../panels/Record/recordingRegionSelection'

/** Selection-only shell API; it never sends Start or a browser display identity. */
export async function regionSelectionCommand(command: 'get_region_selection_capability' | 'choose_region_selection' | 'adjust_region_selection' | 'cancel_region_selection', args?: { selectionId: string; rect?: RecordingRegionRect }): Promise<unknown> {
  const shell = (window as unknown as { __TAURI__?: { core: { invoke: (name: string, value?: unknown) => Promise<unknown> } } }).__TAURI__
  if (!isTauri() || !shell?.core?.invoke) throw new Error('Choose the area in the desktop app.')
  return shell.core.invoke(command, args)
}
