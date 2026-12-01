import type { MutableRefObject } from 'react'
import { UI_RELAY_ARGUMENT_KEYS, type UiCommandResult } from '../lib/events'
import { focusMainWindow } from '../lib/tauri'
import type { UiObservableState } from './uiControlState'
import { pageRefusal, type PageRefusal } from './uiCommandGate'

type FocusExtra = Pick<UiCommandResult, 'in_front' | 'attention_requested' | 'focused' | 'visible' | 'minimized' | 'reason'>

export type FocusWindowApi = typeof focusMainWindow

export async function handleFocusWindowCommand({
  args,
  stateRef,
  answer,
  reject,
  api = focusMainWindow,
}: {
  args: Record<string, unknown>
  stateRef: MutableRefObject<UiObservableState>
  answer: (requested: Record<string, unknown>, state: UiObservableState, extra?: FocusExtra) => void
  reject: (requested: Record<string, unknown>, error: PageRefusal, extra?: FocusExtra) => void
  api?: FocusWindowApi
}): Promise<void> {
  if (Object.keys(args).some((key) => !(UI_RELAY_ARGUMENT_KEYS as readonly string[]).includes(key))) {
    reject(
      {},
      pageRefusal(
        'invalid_args',
        'ui.focus_window takes no arguments.',
        'Call ui.focus_window {} with no arguments.',
        'Unexpected arguments were passed to ui.focus_window.',
      ),
    )
    return
  }
  const outcome = await api()
  if (outcome.status === 'no_desktop') {
    reject(
      {},
      pageRefusal(
        'no_ui_client',
        'Only the ShellX Cut desktop app window can be brought to the front.',
        'Open the ShellX Cut desktop app to use ui.focus_window, or bring this browser window to the front manually.',
        'The connected interface is a browser tab, not the ShellX Cut desktop window.',
      ),
    )
    return
  }
  if (outcome.status === 'error') {
    reject(
      {},
      pageRefusal(
        'conflict',
        outcome.message,
        'Open or click the ShellX Cut desktop window directly, then try again.',
        outcome.message,
      ),
    )
    return
  }
  const { reply } = outcome
  const extra: FocusExtra = {
    in_front: reply.in_front,
    attention_requested: reply.attention_requested,
    focused: reply.focused,
    visible: reply.visible,
    minimized: reply.minimized,
    reason: reply.reason,
  }
  if (reply.in_front) {
    answer({}, stateRef.current, extra)
    return
  }
  const suggested = reply.attention_requested
    ? 'Ask the person to select the ShellX Cut window or its flashing taskbar or dock icon, then retry.'
    : 'Ask the person to click or switch to the ShellX Cut window, then retry.'
  reject(
    {},
    pageRefusal(
      'conflict',
      'The system did not bring the ShellX Cut window to the front.',
      suggested,
      reply.reason,
    ),
    extra,
  )
}
