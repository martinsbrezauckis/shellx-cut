import type { KeyboardEvent } from 'react'
import { Tabs } from '../ds/controls/index'
import { useControl } from '../lib/availability'
import type { WorkspaceMode } from '../layout/useLayout'
import { WORKSPACE_MODES } from './model'

interface WorkspaceModeTabsProps {
  readonly mode: WorkspaceMode
  readonly onMode?: (mode: WorkspaceMode) => void
  /** The id of the visible line that says why, for the greyed Edit tab (aria-describedby). */
  readonly exitReasonId?: string
}

/** The manual's link target of the Record tab; kept out of the entry's literal so the tab's stable id stays `data-cut-mode`. */
const RECORD_TAB_MANUAL = { 'data-cut-manual-id': 'cut.record.open' }

/** Arrow keys, Home and End only MOVE the focus between the workspace tabs; Enter or Space (a click) selects. Changing the
 * whole workspace (Edit to Record) on an arrow press is too heavy, and today's tabs never did it. The shared Tabs
 * select on arrows ("automatic activation"); its root key handler runs after this one and stands down when the event
 * is already handled. */
function moveFocusOnly(event: KeyboardEvent<HTMLDivElement>) {
  const keys = ['ArrowLeft', 'ArrowRight', 'Home', 'End']
  if (!keys.includes(event.key) || event.altKey || event.ctrlKey || event.metaKey) return
  const tabs = [...event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')].filter((tab) => tab.getClientRects().length > 0)
  const here = tabs.indexOf(event.target as HTMLElement)
  if (here < 0 || tabs.length < 2) return
  const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1
    : (here + (event.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length
  event.preventDefault()
  tabs[next].focus()
}

/**
 * Keeps workspace navigation in one header position. Recording supplies its
 * exit answer here instead of replacing the switch with a distant Back button.
 */
export function WorkspaceModeTabs({ mode, onMode, exitReasonId }: WorkspaceModeTabsProps) {
  // In Recording Studio the Edit tab sits inside the bar's exit group: while a capture owns the page it takes the group's answer.
  const exitAnswer = useControl('record-back-edit', {})
  const blocked = mode === 'record' && exitAnswer.state !== 'ready'
  // Keep Space as the global play/pause key: a tab never keeps the focus after a click.
  const blurOnClick = (event: { currentTarget: HTMLElement }) => event.currentTarget.blur()
  const [edit, record] = WORKSPACE_MODES
  // The state attributes of the Edit tab in the Record bar (read by tests and the agent); kept out of the entry literal so they are not counted as ids.
  const exitState = {
    'data-cut-record-back-edit': '',
    'data-cut-record-back-blocked': blocked ? 'true' : undefined,
    'aria-describedby': blocked ? exitReasonId : undefined,
  }
  const inRecord = mode === 'record'
  return (
    <Tabs
      variant="pill"
      label="Workspace mode"
      className="tb-modes"
      data-cut-modes={mode}
      value={mode}
      onKeyDown={moveFocusOnly}
      onChange={(value) => onMode?.(value as WorkspaceMode)}
      tabs={[
        {
          value: 'edit',
          label: edit.label,
          tooltip: edit.hint,
          availability: inRecord ? exitAnswer : undefined,
          props: {
            'data-cut-mode': 'edit',
            ...(inRecord ? { 'data-cut-action': 'record-back-edit', ...exitState } : {}),
            onClick: blurOnClick,
          },
        },
        {
          value: 'record',
          label: record.label,
          tooltip: record.hint,
          icon: <span className="tb-mode-dot" aria-hidden="true" />,
          props: { 'data-cut-mode': 'record', ...RECORD_TAB_MANUAL, onClick: blurOnClick },
        },
      ]}
    />
  )
}
