import type { MutableRefObject } from 'react'
import type { UiCommandResult } from '../lib/events'
import { blockingOverlayConflict } from './uiBlockingOverlay'
import { UI_COMMAND_CONFIRM_TIMEOUT_MS, waitForCommittedState } from './uiCommandCommit'
import type { UiObservableState } from './uiControlState'
import { uiSurface } from './uiSurfaceRegistry'
import { pageRefusals, type PageRefusal } from './uiCommandGate'


function queryTarget(selector: string): HTMLElement | null {
  try {
    return document.querySelector<HTMLElement>(selector)
  } catch {
    return null
  }
}

export async function handleUiOpenCommand({
  args,
  before,
  stateRef,
  openSurface,
  answer,
  reject,
}: {
  args: Record<string, unknown>
  before: UiObservableState
  stateRef: MutableRefObject<UiObservableState>
  openSurface: (id: string) => boolean
  answer: (
    requested: Record<string, unknown>,
    state: UiObservableState,
    extra?: Pick<UiCommandResult, 'surface' | 'selector'>,
  ) => void
  reject: (
    requested: Record<string, unknown>,
    error: PageRefusal,
    extra?: Pick<UiCommandResult, 'surface' | 'selector'>,
  ) => void
}): Promise<void> {
  const panel = typeof args.panel === 'string' ? args.panel : ''
  const requested = { panel }
  const definition = uiSurface(panel)
  if (!definition?.action) {
    reject(requested, pageRefusals.openUnknownSurface(panel), { surface: panel || undefined })
    return
  }
  const blocking = blockingOverlayConflict(panel, definition.action, before)
  if (blocking) {
    reject(
      requested,
      pageRefusals.openBlocked(blocking.message, blocking.suggested_action),
      { surface: panel, selector: blocking.selector ?? definition.selector },
    )
    return
  }
  if (definition.action.kind !== 'focus' && before.open_surface_ids.includes(panel)) {
    reject(requested, pageRefusals.openAlreadyOpen(panel), { surface: panel, selector: definition.selector })
    return
  }
  document.dispatchEvent(new Event('cut:close-topbar-menus'))
  if (!openSurface(panel)) {
    reject(requested, pageRefusals.openNoOpener(panel), { surface: panel, selector: definition.selector })
    return
  }
  const rightTab = definition.action.kind === 'right' ? definition.action.tab : null
  const state = await waitForCommittedState(
    stateRef,
    before.state_revision,
    (current) => {
      if (!current.open_surface_ids.includes(panel)) return false
      const target = queryTarget(definition.selector)
      if (!target) return false
      if (rightTab) {
        return current.right.body_status === 'loaded'
          && !!queryTarget(`[data-cut-right-body-loaded="${rightTab}"]`)
      }
      if (definition.action?.kind !== 'focus') return true
      return document.activeElement === target || target.contains(document.activeElement)
    },
    UI_COMMAND_CONFIRM_TIMEOUT_MS,
    rightTab
      ? (current) => current.right.active_tab === rightTab
        && (current.right.body_status === 'blocked' || current.right.body_status === 'failed')
      : undefined,
  )
  if (state) {
    answer(requested, state, { surface: panel, selector: definition.selector })
    return
  }
  const current = stateRef.current
  const blocked = rightTab !== null
    && current.right.active_tab === rightTab
    && (current.right.body_status === 'blocked' || current.right.body_status === 'failed')
  reject(requested, blocked ? pageRefusals.openBodyBlocked(panel, String(current.right.body_status)) : pageRefusals.openNotConfirmed(panel), { surface: panel, selector: blocked ? current.right.recovery_selector ?? definition.selector : definition.selector })
}
